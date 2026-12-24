//! Wide faces of large models that repeat an image of their own.
use super::{
    repeat::paint_tile,
    surface::{FAMILIES, Recipe},
    tests::{built, light, try_built},
    *,
};
use crate::kernel::{check, doc::Material, glb};
use glam::{DVec3, Vec2};
use serde_json::json;

fn recipe(preset: &str, settings: Value) -> Recipe {
    let settings = settings.as_object().unwrap().clone();
    Recipe::new(Some(&Material { name: "m".into(), preset: Some(preset.into()), settings, ..Material::default() }), &Map::new())
}

#[test]
fn every_repeating_image_meets_itself_at_its_rim() {
    let plain = FAMILIES.iter().map(|f| (f.0, json!({})));
    let rough = ["cast", "sand", "hammered"].map(|r| ("concrete", json!({ "relief": r })));
    for (preset, settings) in plain.chain(rough) {
        let r = recipe(preset, settings.clone());
        if repeat::span(&r) == [1., 1.] {
            continue;
        }
        // Only bricks look different from above.
        for level in [false, true].into_iter().take(if preset == "brick" { 2 } else { 1 }) {
            const N: usize = 256;
            let image = paint_tile(level, &r, N);
            let at = |x: usize, y: usize| light(&image.again([(x as f32 + 0.5) / N as f32, (y as f32 + 0.5) / N as f32], 1.));
            // The step from each column or row to the next one.
            let step = |k: usize, up: bool| (0..N).map(|i| if up { (at(i, k) - at(i, (k + 1) % N)).abs() } else { (at(k, i) - at((k + 1) % N, i)).abs() }).sum::<f32>() / N as f32;
            for up in [false, true] {
                let steps: Vec<f32> = (0..N).map(|k| step(k, up)).collect();
                let most = steps[..N - 1].iter().copied().fold(0., f32::max);
                assert!(steps[N - 1] <= most * 1.1 + 0.002, "{preset} {settings} level {level} up {up}: {} against {most}", steps[N - 1]);
            }
        }
    }
}

/// The surface that a point of a part shows, from whichever image it reads,
/// and whether that image repeats.
fn shows(m: &Model, part: usize, p: DVec3) -> (f32, bool) {
    let (f, solid) = (m.finish.as_ref().unwrap(), &m.parts[part].solid);
    let coat = &f.coats[part];
    let mut best = (f64::INFINITY, 0., false);
    for (t, uv) in f.uvs[part].iter().enumerate() {
        let [a, b, c] = solid.corners(t);
        let n = (b - a).cross(c - a);
        let q = p - n * ((p - a).dot(n) / n.length_squared());
        let w = [(c - b).cross(q - b), (a - c).cross(q - c), (b - a).cross(q - a)].map(|x| (x.dot(n) / n.length_squared()) as f32);
        if w.iter().any(|w| *w < -1e-5) || q.distance(p) >= best.0 {
            continue;
        }
        let uv = (0..3).map(|k| Vec2::from_array(uv[k]) * w[k]).sum::<Vec2>().to_array();
        let of = coat.of.get(t).copied().unwrap_or(0);
        let l = if of > 0 { light(&f.repeated(of as usize - 1, uv, 1.)) } else { light(&f.sample(uv, 1.)) };
        best = (q.distance(p), l, of > 0);
    }
    (best.1, best.2)
}

const HOUSE: &str = "const brick = material(\"brick\", \"brick\", { wear: 0, dirt: 0.2 })
part(\"walls\", box(6, 3, 5).cut(box(5.4, 4, 4.4)).cut(box(1, 2, 2).move([0.7, -0.5, -2.5])).on([0, 0, 0]), { material: brickDECALS })
part(\"knob\", box(0.05, 0.05, 0.05).move([0.1, 1, -2.52]), { material: material(\"brass\", \"brass\"), parent: \"walls\", touches: [\"walls\"] })
finish({ repeat: REPEAT, atlas: ATLAS })";
fn house(repeat: bool, atlas: u32, decals: &str) -> Model {
    let source = HOUSE.replace("REPEAT", &repeat.to_string()).replace("ATLAS", &atlas.to_string()).replace("DECALS", decals);
    let options = Options { limit: Some(4096), quality: Quality::Final, ..Options::default() };
    try_built(&source, &options).unwrap_or_else(|f| panic!("{f}"))
}

#[test]
fn repeated_bricks_lie_where_baked_ones_do() {
    let (own, baked) = (house(true, 512, ""), house(false, 4096, ""));
    // Two walls, each on both sides of the door or of a corner.
    for (from, along) in [(DVec3::new(-2.8, 0.6, -2.5), DVec3::X), (DVec3::new(3., 0.6, -2.2), DVec3::Z)] {
        let points: Vec<DVec3> = (0..1200).map(|i| from + along * (0.035 * f64::from(i % 60)) + DVec3::Y * (0.035 * f64::from(i / 60))).collect();
        let list = |m: &Model| points.iter().map(|&p| shows(m, 0, p)).collect::<Vec<_>>();
        let (a, b) = (list(&own), list(&baked));
        assert!(a.iter().all(|x| x.1) && b.iter().all(|x| !x.1));
        let mean = |l: &[(f32, bool)]| l.iter().map(|x| x.0).sum::<f32>() / l.len() as f32;
        let (ma, mb) = (mean(&a), mean(&b));
        let sum = |f: &dyn Fn(f32, f32) -> f32| a.iter().zip(&b).map(|(a, b)| f(a.0 - ma, b.0 - mb)).sum::<f32>();
        let alike = sum(&|a, b| a * b) / (sum(&|a, _| a * a) * sum(&|_, b| b * b)).sqrt();
        println!("alike {alike} means {ma} {mb}");
        assert!(alike > 0.5, "joints lie elsewhere: {alike}");
    }
}

#[test]
fn small_models_keep_one_image() {
    for source in ["part(\"a\", box(0.6, 0.5, 0.4), { material: material(\"m\", \"oak\") })", "part(\"a\", box(1.4, 0.03, 0.8), { material: material(\"m\", \"brick\") })"] {
        let m = built(source);
        let f = m.finish.as_ref().unwrap();
        assert!(f.tiles.is_empty() && f.coats.iter().all(|c| c.of.is_empty()));
    }
}

#[test]
fn split_faces_keep_the_shape() {
    let (own, baked) = (house(true, 512, ""), house(false, 512, ""));
    let (a, b) = (&own.parts[0].solid, &baked.parts[0].solid);
    a.validate().unwrap();
    assert!(a.triangles.len() > b.triangles.len(), "dirt needs corners");
    assert!((a.area() - b.area()).abs() < 1e-6 && (a.volume() - b.volume()).abs() < 1e-6);
    assert!(a.triangles.len() < 6000, "{}", a.triangles.len());
}

#[test]
fn a_decal_and_a_body_with_bones_stay_in_the_shared_image() {
    let m = house(true, 512, ", decals: [{ sign: \"circle\", at: spot([-1.5, 1.5, -2.5], \"front\"), size: 0.4, color: \"#ffffff\" }]");
    assert!(!shows(&m, 0, DVec3::new(-1.5, 1.5, -2.5)).1, "its face shows it");
    assert!(shows(&m, 0, DVec3::new(-1.5, 1.5, 2.5)).1, "the wall behind repeats");
}

#[test]
fn a_glb_carries_repeating_images_with_their_tint() {
    let m = house(true, 512, "");
    let file = glb::write(&m).unwrap();
    let long = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let json: Value = serde_json::from_slice(&file[20..20 + long]).unwrap();
    let wide = json["materials"].as_array().unwrap().iter().position(|m| m["name"].as_str().unwrap().ends_with(".wide")).expect("a repeating material");
    let of = json["meshes"].as_array().unwrap().iter().flat_map(|m| m["primitives"].as_array().unwrap()).filter(|p| p["material"] == wide);
    let mut some = false;
    for p in of {
        some = true;
        assert!(p["attributes"]["COLOR_0"].is_u64() && p["attributes"]["TEXCOORD_0"].is_u64());
    }
    assert!(some);
    // Without a sampler that says otherwise, glTF images repeat.
    let samplers = json["samplers"].as_array().cloned().unwrap_or_default();
    assert!(samplers.iter().all(|s| s["wrapS"].is_null() || s["wrapS"] == 10497));
}

#[test]
fn the_same_house_gives_the_same_bytes() {
    let once = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| glb::write(&house(true, 512, "")).unwrap())
    };
    assert!(once(1) == once(5));
}

#[test]
fn a_model_that_moves_stays_within_its_pieces() {
    // Eighteen colours of brick, wide enough to repeat, on a house with a door.
    let boards: String = (0..18).map(|i| format!("part(\"b{i}\", box(4, 0.4, 0.1).move([0, {}, 0]), {{ material: material(\"m{i}\", \"brick\", {{ color: \"#a0{:02x}40\" }}), parent: \"a\" }})\n", 0.4 * f64::from(i), 40 + i * 8)).collect();
    let source = format!("part(\"a\", box(4, 0.4, 0.1).move([0, -0.4, 0]), {{ material: material(\"base\", \"stone\") }})\n{boards}part(\"door\", box(1, 2, 0.05).move([0, 0, -2]), {{ parent: \"a\", joint: hinge({{ axis: \"y\", at: [0.5, 0, -2], limits: [0, 90] }}) }})");
    let doc = crate::kernel::recipe::program(&source, &Map::new()).unwrap_or_else(|f| panic!("{f}")).doc;
    let m = built(&source);
    let f = m.finish.as_ref().unwrap();
    // One draw for each pair of a material and an image.
    let mut drawn = std::collections::BTreeSet::new();
    for (i, p) in m.parts.iter().enumerate() {
        for (t, &o) in p.solid.owner.iter().enumerate() {
            drawn.insert((p.solid.surfaces[o as usize].material.or(p.material), f.coats[i].of.get(t).copied().unwrap_or(0)));
        }
    }
    println!("{} drawn, {} images", drawn.len(), f.tiles.len());
    assert!(!f.tiles.is_empty() && drawn.len() <= check::PIECES);
    assert!(!check::check(&m, &doc).findings.iter().any(|f| f.code == "too_many_pieces"));
}
