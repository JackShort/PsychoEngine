//! Levels in the file, read back with a parser that knows nothing of them.
use super::*;
use crate::kernel::{
    check::fixtures::*,
    levels::{Want, reduce},
    mesh::{Set, tests::example},
};

fn made(name: &str, portable: bool, wants: &[usize]) -> (Model, Dressing, Vec<Level>) {
    let (model, _) = example(name);
    let dressing = Dressing { portable, ..dressing(&model, name) };
    let set = Set::of(&model, &dressing).unwrap();
    let wants: Vec<Want> = wants.iter().map(|&n| Want { triangles: Some(n), error: None, maps: None, shell: None }).collect();
    let levels = reduce(&set, &wants).unwrap();
    (model, dressing, levels)
}
fn count(mesh: &gltf::Mesh) -> usize {
    mesh.primitives().map(|p| p.indices().unwrap().count() / 3).sum()
}
fn json_of(file: &[u8]) -> Value {
    let long = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&file[20..20 + long]).unwrap()
}

#[test]
fn each_mesh_names_its_cheaper_versions_and_the_scene_shows_none_of_them() {
    let (model, dressing, levels) = made("duck", true, &[16000, 800]);
    let file = write_levels(&model, &dressing, None, &levels).unwrap();
    assert!(validate(&file).is_empty(), "{:?}", validate(&file));
    let back = gltf::Gltf::from_slice(&file).unwrap();
    let doc = json_of(&file);
    let mut seen = [0; 3];
    let mut open: Vec<gltf::Node> = back.default_scene().unwrap().nodes().collect();
    while let Some(n) = open.pop() {
        open.extend(n.children());
        assert!(!n.name().unwrap().contains(".lod"), "{:?} is in the scene", n.name());
        let Some(mesh) = n.mesh() else { continue };
        let raw = &doc["nodes"][n.index()];
        let ids = raw["extensions"]["MSFT_lod"]["ids"].as_array().unwrap();
        assert_eq!(ids.len(), 2);
        // Whatever takes the place of a node takes its children away.
        assert_eq!(n.children().count(), 0);
        let cover: Vec<f64> = raw["extras"]["MSFT_screencoverage"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert!(cover.len() == 3 && cover[0] >= cover[1] && cover[1] > 0. && cover[2] == 0., "{cover:?}");
        seen[0] += count(&mesh);
        for (k, id) in ids.iter().enumerate() {
            let low = back.nodes().nth(id.as_u64().unwrap() as usize).unwrap();
            assert_eq!((low.skin().map(|s| s.index()), low.transform().matrix()), (n.skin().map(|s| s.index()), n.transform().matrix()));
            let names = |m: gltf::Mesh| m.primitives().map(|p| p.material().name().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
            // Only a coat may be gone far away, and it has none of its own colours.
            let (near, far) = (names(n.mesh().unwrap()), names(low.mesh().unwrap()));
            assert!(far.is_subset(&near) && near.difference(&far).all(|m| k == 1 && m.ends_with(".coat")), "{near:?} became {far:?}");
            seen[k + 1] += count(&low.mesh().unwrap());
        }
    }
    assert_eq!(seen, [model.triangles(), levels[0].set.triangles(), levels[1].set.triangles()]);
}

#[test]
fn one_level_can_be_a_file_of_its_own_with_all_the_parts() {
    let (model, dressing, levels) = made("crate", true, &[1500]);
    let file = write_level(&model, &dressing, None, &levels[0]).unwrap();
    assert!(validate(&file).is_empty(), "{:?}", validate(&file));
    let back = gltf::Gltf::from_slice(&file).unwrap();
    assert_eq!(back.meshes().map(|m| count(&m)).sum::<usize>(), levels[0].set.triangles());
    for p in &model.parts {
        assert!(back.nodes().any(|n| n.name() == Some(&p.name)), "{} is missing", p.name);
    }
}

#[test]
fn levels_of_another_model_are_refused() {
    let (_, _, levels) = made("crate", false, &[1500]);
    let other = model(vec![part("a", block([1.; 3], [0.; 3]))]);
    assert_eq!(write_levels(&other, &Dressing::default(), None, &levels).unwrap_err().code, "export_mismatch");
}

#[test]
fn meshes_without_a_recipe_become_a_file_with_skin_and_materials() {
    let (_, mut set) = example("duck");
    set.pieces[0].place = DAffine3::from_translation(DVec3::Y);
    let file = write_set(&set, &[], "duck").unwrap();
    let bad: Vec<_> = validate(&file).into_iter().filter(|i| i.severity == Severity::Error).collect();
    assert!(bad.is_empty(), "{bad:?}");
    let back = gltf::Gltf::from_slice(&file).unwrap();
    assert_eq!(back.meshes().map(|m| count(&m)).sum::<usize>(), set.triangles());
    assert_eq!(back.skins().next().unwrap().joints().count(), set.joints.len());
    let used: std::collections::BTreeSet<&str> = back.materials().filter_map(|m| m.name()).collect();
    assert!(used.len() > 1 && used.iter().all(|n| set.materials.iter().any(|m| m == n)), "{used:?}");
}
