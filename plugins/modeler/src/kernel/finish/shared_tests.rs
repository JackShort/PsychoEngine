//! Materials of the project: what is laid out, what is left alone.
use super::*;
use crate::kernel::{eval, glb, recipe};
use glam::{DVec2, DVec3};

fn made(source: &str) -> Model {
    let run = recipe::program(source, &Map::new()).unwrap_or_else(|f| panic!("{f}"));
    let mut m = eval::evaluate(&run.doc, &mut eval::Cache::default()).unwrap().0;
    finish(&mut m, &run.doc.finish, &Options { limit: Some(256), ..Options::default() }, &mut Cache::default()).unwrap();
    m
}
fn refused(source: &str) -> Box<Fault> {
    recipe::program(source, &Map::new()).unwrap_err()
}
/// For each triangle, the directions in space of one metre to the right and
/// up in the image.
fn ways(m: &Model, part: usize) -> Vec<(DVec3, DVec3, DVec3)> {
    let uvs = glb::dressing(m, "").uvs;
    let solid = &m.parts[part].solid;
    let one = |(t, uv): (usize, &[[f32; 2]; 3])| {
        let [a, b, c] = solid.corners(t);
        let uv = uv.map(|x| glam::Vec2::from_array(x).as_dvec2());
        let (d1, d2): (DVec2, DVec2) = (uv[1] - uv[0], uv[2] - uv[0]);
        let det = d1.perp_dot(d2);
        let down = ((c - a) * d1.x - (b - a) * d2.x) / det;
        (((b - a) * d2.y - (c - a) * d1.y) / det, -down, solid.normal(t))
    };
    uvs[&part].iter().enumerate().map(one).collect()
}

#[test]
fn one_unit_is_one_metre_and_stands_upright() {
    let m = made("part(\"a\", box(2, 1, 0.5).bevel(\"all\", 0.03), { material: material(\"hull\", { shared: \"painted_steel\" }) })");
    assert!(m.finish.is_none(), "nothing is painted for it");
    let mut flat = 0;
    for (right, up, n) in ways(&m, 0) {
        assert!((right.length() - 1.).abs() < 0.03 && (up.length() - 1.).abs() < 0.03, "{right} {up}");
        // The three-sided corner between bevels is laid out a little askew.
        assert!(right.cross(up).dot(n) > if n.abs().min_element() > 0.3 { 0.5 } else { 0.99 }, "mirrored: {right} {up} on {n}");
        if n.y.abs() < 0.01 && n.abs().max_element() > 0.999 {
            flat += 1;
            assert!(up.y > 0.999, "up on a wall is up in the image, not {up} on {n}");
        }
        if n.y > 0.999 {
            assert!(right.x > 0.999, "{right}");
        }
    }
    assert!(flat >= 8);
}

#[test]
fn a_grain_turns_it_and_a_curve_unrolls() {
    let plank = made("part(\"a\", box(2, 0.5, 0.03).paint(material(\"hull\", { shared: \"planks\" }), { grain: \"y\" }))");
    for (right, _, n) in ways(&plank, 0).into_iter().filter(|w| w.2.y.abs() < 0.5) {
        assert!(right.y.abs() > 0.999, "along the grain, not {right} on {n}");
    }
    let drum = made("part(\"a\", cylinder(0.5, 2, { segments: 64 }), { material: material(\"hull\", { shared: \"x\" }) })");
    for (right, up, _) in ways(&drum, 0).into_iter().filter(|w| w.2.y.abs() < 0.5) {
        assert!(up.y > 0.999 && (right.length() - 1.).abs() < 0.01, "{right} {up}");
    }
}

#[test]
fn it_lies_beside_painted_faces_and_leaves_them_as_they_are() {
    let of = |shared: &str| {
        made(&format!(
            "const own = material(\"own\", \"wood\")
part(\"a\", box(1, 1, 1).paint(own, \"top\"), {{ material: material(\"hull\", {{ {shared} }}) }})
part(\"b\", box(0.2, 0.2, 0.2).on([2, 0, 0]), {{ material: own }})"
        ))
    };
    let m = of("shared: \"painted_steel\"");
    let f = m.finish.as_ref().unwrap();
    let hull = m.materials.iter().position(|m| m.name == "hull").unwrap();
    assert!(!f.textured[hull]);
    let d = glb::dressing(&m, "");
    // Its faces take no room in the shared image, and the others keep theirs.
    let paint = |t: usize| m.parts[0].solid.surfaces[m.parts[0].solid.owner[t] as usize].material.or(m.parts[0].material);
    for (t, uv) in d.uvs[&0].iter().enumerate() {
        if paint(t) == Some(hull as u32) {
            assert_eq!(f.uvs[0][t], [[0.; 2]; 3]);
            assert_ne!(uv, &f.uvs[0][t]);
        } else {
            assert_eq!(uv, &f.uvs[0][t]);
        }
    }
    assert_eq!(d.uvs[&1], f.uvs[1]);
    // The size of the image follows from the wood alone.
    assert!(of("color: \"#ff0000\"").finish.unwrap().texel > f.texel);
    assert_eq!(shared::worn(&m).into_iter().collect::<Vec<_>>(), [("hull".to_owned(), "painted_steel".to_owned())]);
}

#[test]
fn the_file_for_the_engine_does_not_depend_on_the_projects_material() {
    let mut m = made("part(\"a\", box(1, 1, 1), { material: material(\"steel\", { shared: \"painted_steel\" }) })");
    let plain = glb::write(&m).unwrap();
    m.materials[0].stand_in = Some(shared::look(Some("#ff0000"), Some(0.2), Some(1.), None, None));
    assert!(glb::write(&m).unwrap() == plain);
    let slot = |bytes: &[u8]| -> Value {
        let n = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        serde_json::from_slice::<Value>(&bytes[20..20 + n]).unwrap()["materials"][0].clone()
    };
    let own = slot(&plain);
    assert_eq!((own["name"].as_str(), own["extras"]["modeler"]["shared"].as_str()), (Some("steel"), Some("painted_steel")));
    assert_eq!(own["pbrMetallicRoughness"]["baseColorFactor"], serde_json::json!([1., 1., 1., 1.]));
    // Other programs get what it looks like today.
    let file = glb::write_with(&m, &glb::Dressing { portable: true, ..glb::dressing(&m, "") }).unwrap();
    let pbr = &slot(&file)["pbrMetallicRoughness"];
    assert_eq!((pbr["baseColorFactor"][0].as_f64(), pbr["baseColorFactor"][1].as_f64(), pbr["metallicFactor"].as_f64()), (Some(1.), Some(0.), Some(1.)));
    assert!(!glb::validate(&file).iter().any(|i| i.severity == glb::Severity::Error));
}

#[test]
fn everything_beside_it_is_refused_with_the_place_to_put_it() {
    let f = refused("material(\"hull\", { shared: \"painted_steel\", color: \"#ff0000\", wear: 0.4, layers: [{ color: \"#00ff00\" }] })");
    assert_eq!(f.code, "shared_material");
    for word in ["painted_steel", "Set color", "material.set", "wear, layers belong"] {
        assert!(f.message.contains(word), "{word}: {}", f.message);
    }
    for more in ["dirt: 0.1", "roughness: 0.5", "anisotropy: { strength: 0.5 }", "shading: { family: \"skin\" }"] {
        assert_eq!(refused(&format!("material(\"hull\", {{ shared: \"x\", {more} }})")).code, "shared_material", "{more}");
    }
    assert_eq!(refused("material(\"hull\", \"steel\", { shared: \"x\" })").code, "shared_material");
    // A preset's name says nothing then.
    let doc = recipe::program("part(\"a\", box(1, 1, 1), { material: material(\"steel\", { shared: \"x\" }) })", &Map::new()).unwrap().doc;
    assert_eq!((doc.materials[0].preset.as_deref(), doc.materials[0].shared.as_deref()), (None, Some("x")));
}

#[test]
fn a_sign_on_it_is_reported() {
    let of = |more: &str| {
        let source = format!("const hull = material(\"hull\", {{ shared: \"x\" }})\npart(\"a\", box(1, 1, 1){more}, {{ material: hull, decals: [{{ text: \"07\", at: \"front\", size: 0.2 }}] }})");
        let run = recipe::program(&source, &Map::new()).unwrap();
        let m = eval::evaluate(&run.doc, &mut eval::Cache::default()).unwrap().0;
        crate::kernel::check::check(&m, &run.doc).findings.into_iter().any(|f| f.code == "decal_on_shared")
    };
    assert!(of(""));
    assert!(!of(".paint(material(\"plate\", \"paint\"), \"front\")"));
}
