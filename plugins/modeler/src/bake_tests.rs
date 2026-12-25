//! Baked maps in assets as the importer and the player read them: levels with
//! maps of their own, and `model.bake`.
use super::{
    cheap_tests::asset,
    levels, mesh,
    skin::Skin,
    tests::{Lab, code},
};
use crate::kernel::mesh::Mesh;
use art::visual::Imported;
use glam::Vec3;
use serde_json::{Value, json};
use world::Asset;

/// A board with a red and a blue half and a knob on each.
const BOARD: &str = r##"
const red = material("red", { color: "#c02020", roughness: 0.8 }), blue = material("blue", { color: "#2030c0", roughness: 0.3 })
const half = (x) => box(0.5, 0.1, 0.5).bevel("all", 0.01).at([x, 0, 0]).add(sphere(0.1).at([x, 0.05, 0]))
part("a", half(-0.25), { material: red })
part("b", half(0.25), { material: blue })
"##;

/// What a level shows at a place of a triangle.
fn shown((asset, bytes, model): &(Asset, Vec<u8>, Imported), level: usize) -> (Mesh, Skin) {
    (mesh::read(model, level).unwrap().set.whole(), Skin::read(asset, bytes, model, level).unwrap())
}

#[test]
fn a_level_can_have_maps_of_its_own() {
    let lab = Lab::new();
    let source = |maps: &str| format!("{BOARD}finish({{ levels: [{{ triangles: 300 }}, {{ triangles: 120{maps} }}] }})");
    let plain = lab.build(json!({"id":"shared","source":source(""),"quality":"draft","views":[]})).unwrap();
    let out = lab.build(json!({"id":"board","source":source(", maps: true"),"quality":"draft","views":[]})).unwrap();
    println!("{:#}", out["levels"]);
    let [first, last] = [0, 1].map(|i| &out["levels"][i]);
    assert_eq!(first, &plain["levels"][0]);
    assert!(first.get("maps").is_none() && last["maps"]["texels"] == 512 && last["maps"]["missed"].as_f64().unwrap() < 0.01, "{last}");
    assert!(last["goodTo"].as_u64() >= plain["levels"][1]["goodTo"].as_u64(), "{last} {}", plain["levels"][1]);
    let made = asset(&lab, "board");
    assert_eq!(made.0.settings["levels"]["wants"][1], json!({"triangles":120,"maps":true}));
    for p in &made.2.model.pieces {
        assert!(p.level_materials.len() == 2 && p.level_materials[0].is_none(), "{:?}", p.level_materials);
        assert_ne!(p.coarse_material().texture, p.material.texture);
    }
    assert!(asset(&lab, "shared").2.model.pieces.iter().all(|p| p.level_materials.is_empty()));
    let (low, skin) = shown(&made, 2);
    let paint = skin.paint(&low, 1.);
    let mut seen = [0; 2];
    for (t, tri) in low.triangles.iter().enumerate() {
        let x = tri.iter().map(|&i| low.positions[i as usize].x).sum::<f32>() / 3.;
        // Where the halves meet, each shows some of the other.
        if x.abs() < 0.02 {
            continue;
        }
        let look = paint(t, [1. / 3.; 2], 1e-4);
        let (want, rough) = if x < 0. { (Vec3::new(0.527, 0.0144, 0.0144), 0.8) } else { (Vec3::new(0.0144, 0.0296, 0.527), 0.3) };
        assert!((look.color - want).abs().max_element() < 0.09 && (look.rough - rough).abs() < 0.03, "{t} at {x}: {look:?}");
        seen[usize::from(x > 0.)] += 1;
    }
    assert!(seen[0] > 10 && seen[1] > 10, "{seen:?}");

    let e = lab.build(json!({"id":"board","source":source(", maps: 300"),"quality":"draft","views":[]})).unwrap_err();
    assert!(engine::error::message("model.build", &e).to_string().contains("1024"), "{e}");
}

/// Far away the coat is gone. The body must not keep the shade that lay under
/// it, nor lose the colour that stands for it.
#[test]
fn maps_of_a_bare_level_do_not_show_the_coat_that_is_gone() {
    let lab = Lab::new();
    for (kind, id) in [("fur", "furry"), ("scales", "scaly")] {
        let source = format!("const skin = material(\"skin\", {{ color: \"#a06030\" }})\npart(\"egg\", ellipsoid(0.22, 0.34, 0.2).on([0, 0, 0]), {{ material: skin, coat: {{ kind: \"{kind}\", length: 0.04, triangles: 9000 }} }})\nfinish({{ levels: [{{ triangles: 4500, maps: true, shell: false }}, {{ triangles: 600, maps: true, shell: false }}] }})");
        let out = lab.build(json!({"id":id,"source":source,"quality":"draft","views":[]})).unwrap();
        println!("{kind} {:#}", out["levels"]);
        let made = asset(&lab, id);
        let is = |k: u32| crate::kernel::glb::is_coat(made.2.model.pieces[k as usize].material_name.as_deref().unwrap_or(""));
        // The body alone, on average over its area.
        let body = |level: usize| {
            let (low, skin) = shown(&made, level);
            let paint = skin.paint(&low, 1.);
            let (mut open, mut color, mut all) = (0., Vec3::ZERO, 0.);
            for t in (0..low.triangles.len()).filter(|&t| !is(low.material(t))) {
                let (look, area) = (paint(t, [1. / 3.; 2], 1e-4), low.cross(t).length() as f32);
                (open, color, all) = (open + look.open * area, color + look.color * area, all + area);
            }
            println!("{kind} level {level}: open {}, colour {}", open / all, color / all);
            (open / all, color / all)
        };
        let [full, near, far] = [0, 1, 2].map(body);
        for (open, color) in [near, far] {
            assert!(open > 0.9, "{kind}: the body is as dark as below its coat, {open}");
            assert!((color / full.1 - 1.).abs().max_element() < 0.05, "{kind}: {color} of {}", full.1);
        }
    }
}

/// With the last level the coat goes, and the model must not change its colour.
/// The player squares the numbers of images but not those of vertices, so the
/// coat has to allow for that where the body wears an image.
#[test]
fn a_coat_shows_the_colour_of_its_body_in_the_player() {
    use crate::kernel::{coat::CUTOFF, finish::ray::Scene, glb::{drawn, is_coat}};
    let lab = Lab::new();
    let mut bad = vec![];
    for (kind, color) in [("fur", "#a06030"), ("feathers", "#a06030"), ("scales", "#a06030"), ("shingles", "#a06030"), ("straw", "#a06030"), ("leaves", "#a06030"), ("down", "#3a3026"), ("fur", "#e8e0d0")] {
        for bake in [true, false] {
            let source = format!("const skin = material(\"skin\", {{ color: \"{color}\", wear: 0, dirt: 0 }})\npart(\"egg\", ellipsoid(0.22, 0.34, 0.2).on([0, 0, 0]), {{ material: skin, coat: {{ kind: \"{kind}\", length: 0.04, vary: 0 }} }})\nfinish({{ bake: {bake} }})");
            lab.build(json!({"id":"egg","source":source,"quality":"draft","views":[]})).unwrap();
            let made = asset(&lab, "egg");
            let (mesh, skin) = shown(&made, 0);
            let paint = skin.paint(&mesh, 1.);
            let name = |t: u32| made.2.model.pieces[mesh.material(t as usize) as usize].material_name.as_deref().unwrap_or("");
            let corners: Vec<_> = mesh.triangles.iter().map(|t| t.map(|i| mesh.positions[i as usize])).collect();
            let scene = Scene::new(&corners);
            let (mut body, mut coat, mut all) = (Vec3::ZERO, Vec3::ZERO, 0.);
            for t in (0..mesh.triangles.len()).filter(|&t| !is_coat(name(t as u32))) {
                let area = mesh.cross(t).length() as f32;
                let n = mesh.cross(t).as_vec3().normalize_or_zero();
                // From outside straight down, through what is cut out.
                let mut from = corners[t].iter().sum::<Vec3>() / 3. + n * 0.1;
                let top = loop {
                    let hit = scene.first(from, -n, 0.2, |_, _| true).unwrap();
                    let [u, v] = hit.at;
                    let uv = mesh.triangles[hit.triangle as usize].map(|i| mesh.uvs[0].at[i as usize]);
                    let clear = drawn(name(hit.triangle)).is_some_and(|p| p.at((uv[0] * (1. - u - v) + uv[1] * u + uv[2] * v).to_array())[1] < CUTOFF);
                    if !clear {
                        break hit;
                    }
                    from -= n * (hit.distance + 1e-6);
                };
                let own = paint(t, [1. / 3.; 2], 1e-4).color;
                (body, coat, all) = (body + own * area, coat + paint(top.triangle as usize, top.at, 1e-4).color * area, all + area);
            }
            let share = coat / body;
            println!("{kind} on {color}, bake {bake}: the body shows {}, the coat {}, {share}", body / all, coat / all);
            // Hardly a picture with shades is as bright on average as white fur.
            let most = if color == "#e8e0d0" { 0.09 } else { 0.05 };
            if (share - 1.).abs().max_element() > most {
                bad.push(format!("{kind} on {color}, bake {bake}: {share}"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// A ball in lists of numbers, with texture coordinates.
fn ball(n: usize, radius: f64) -> Value {
    let (mut p, mut uv, mut t) = (vec![], vec![], vec![]);
    for j in 0..=n {
        for i in 0..=2 * n {
            let (a, b) = (i as f64 / n as f64 * std::f64::consts::PI, j as f64 / n as f64 * std::f64::consts::PI);
            p.push([radius * b.sin() * a.cos(), radius * b.cos(), radius * b.sin() * a.sin()]);
            uv.push([i as f64 / (2 * n) as f64, j as f64 / n as f64]);
            let k = j * (2 * n + 1) + i;
            if i < 2 * n && j < n {
                t.extend([[k, k + 1, k + 2 * n + 2], [k, k + 2 * n + 2, k + 2 * n + 1]]);
            }
        }
    }
    let t: Vec<_> = t.into_iter().filter(|t: &[usize; 3]| (0..3).all(|k| p[t[k]] != p[t[(k + 1) % 3]])).collect();
    json!({"positions":p,"triangles":t,"uvs":uv,"crease":180})
}

#[test]
fn a_cheap_model_gets_the_look_of_a_detailed_one() {
    let lab = Lab::new();
    lab.build(json!({"id":"high","source":"const wood = material(\"wood\", { color: \"#805020\", roughness: 0.4 })\npart(\"ball\", sphere(0.5).cut(cylinder(0.6, 0.04).cut(cylinder(0.47, 0.1))), { material: wood })","quality":"draft","views":[]})).unwrap();
    let ask = json!({"base":lab.head(),"id":"low","high":"high","low":{"mesh":ball(8, 0.5)},"size":512,"files":["height", "curvature"]});
    let out = lab.put("model.bake", ask.clone()).unwrap();
    super::tests::keep(&out, "bake_ball");
    println!("{out:#}");
    assert!(out["previews"][0].is_string() && out["saved"].is_object() && out["verdict"].is_string());
    // The layout of the ball is fine as it is.
    assert_eq!((&out["maps"]["uv"], &out["maps"]["sheets"], &out["rays"]["missed"]), (&json!("kept"), &json!(1), &json!(0.0)));
    let range = &out["files"]["height"]["range"];
    assert!((range[0].as_f64().unwrap() + 0.02).abs() < 0.03 && std::fs::exists(out["files"]["height"]["file"].as_str().unwrap()).unwrap(), "{range}");
    let (a, bytes, model) = asset(&lab, "low");
    let m = &model.model.pieces[0].material;
    assert!(model.model.pieces.len() == 1 && m.texture.is_some() && a.settings.get("record").is_none());
    assert!((m.average[0] / m.average[2] - 0.216 / 0.0144).abs() < 6., "{:?}", m.average);
    // It is a model like any other, and may have levels.
    let more = lab.put("model.levels", json!({"base":lab.head(),"id":"low","levels":[60]})).unwrap();
    assert_eq!(more["levels"][0]["triangles"], 60);
    assert_eq!(bytes.len(), a.bytes);

    // The same again gives the same bytes.
    let twice = lab.put("model.bake", json!({"base":lab.head(),"id":"other","high":"high","low":ask["low"],"size":512,"views":[]})).unwrap();
    assert_eq!(twice["digest"], out["digest"]);
    assert!(twice.get("previews").is_none());

    // Only the normals: the colour stays.
    let mut list = ball(8, 0.5);
    list["materials"] = json!([0].repeat(list["triangles"].as_array().unwrap().len()));
    let out = lab.put("model.bake", json!({"base":lab.head(),"id":"green","high":"high","low":{"mesh":list,"materials":[{"name":"paint","color":"#20c040"}]},"maps":["normal"],"uv":"new","size":512,"views":[]})).unwrap();
    assert_eq!(out["maps"]["uv"], "new");
    let c = asset(&lab, "green").2.model.pieces[0].material.average;
    assert!(c[1] > 0.4 && c[0] < 0.05, "{c:?}");
}

/// Several detailed models, two materials, glass, and a hinge.
#[test]
fn parts_with_equal_names_go_together() {
    let lab = Lab::new();
    let make = |id: &str, source: &str| lab.build(json!({"id":id,"source":source,"quality":"draft","views":[]})).unwrap();
    // The lip of the frame covers the rim of the door.
    let frame = "part(\"frame\", box(1, 1, 0.1).cut(box(0.6, 0.6, 1)), { material: material(\"white\", { color: \"#e0e0e0\" }) })";
    let door = "part(\"door\", box(0.8, 0.8, 0.02).at([0, 0, 0.07]).add(sphere(0.02).at([0.2, 0, 0.06])), { material: material(\"red\", { color: \"#c02020\" }) })";
    make("frame_high", frame);
    make("door_high", door);
    make("low", r##"
const wall = part("frame", box(1, 1, 0.1).cut(box(0.6, 0.6, 1)), { material: material("wall", { color: "#808080" }) })
const door = part("door", box(0.8, 0.8, 0.02).at([0, 0, 0.07]), { parent: wall, material: material("leaf", { color: "#808080" }), joint: hinge({ axis: "y", at: [-0.4, 0, 0.07], limits: [0, 90] }) })
part("pane", box(0.1, 0.1, 0.03).at([0, 0.2, 0.07]), { parent: door, material: material("glass", { color: "#c0e0e0", opacity: 0.3 }) })
"##);
    let bake = |id: &str, more: Value| {
        let mut a = json!({"base":lab.head(),"id":id,"high":["frame_high","door_high"],"low":"low","size":512,"extrude":0.15,"views":[]});
        more.as_object().unwrap().iter().for_each(|(k, v)| a[k] = v.clone());
        let out = lab.put("model.bake", a).unwrap();
        (out, asset(&lab, id))
    };
    // How red each part is on the side that the lip covers.
    let front = |made: &(Asset, Vec<u8>, Imported), name: &str| {
        let (low, skin) = shown(made, 0);
        let paint = skin.paint(&low, 1.);
        let (mut red, mut all) = (0., 0.);
        for t in (0..low.triangles.len()).filter(|&t| low.cross(t).normalize_or_zero().z < -0.9) {
            let piece = &made.2.model.pieces[low.material(t) as usize];
            if piece.node.is_none_or(|n| made.2.model.rig.nodes[n].name != name) {
                continue;
            }
            for at in (0..210).map(|k| [(k % 15) as f32, (k / 15) as f32].map(|x| (x + 0.5) / 15.)).filter(|at| at[0] + at[1] < 1.) {
                let look = paint(t, at, 1e-4);
                let area = low.cross(t).length() as f32;
                all += area;
                red += if look.color.x > 4. * look.color.y { area } else { 0. };
            }
        }
        red / all
    };
    let (out, made) = bake("both", json!({}));
    println!("{out:#}");
    assert!(front(&made, "door") > 0.98 && front(&made, "frame") < 0.02, "{} {}", front(&made, "door"), front(&made, "frame"));
    assert!(out["notices"].to_string().contains("glass"), "{out}");
    assert!(made.2.model.pieces.iter().filter(|p| crate::skin::bound(p) == Some("light passes through it")).count() == 1, "the pane lost its glass");
    // Without names the rays from the rim of the door meet the lip first.
    let (_, mixed) = bake("mixed", json!({"match":false}));
    assert!(front(&mixed, "door") < 0.7, "{}", front(&mixed, "door"));
    // One material of the two.
    let (_, one) = bake("one", json!({"slots":["leaf"]}));
    let shades = |made: &(Asset, Vec<u8>, Imported)| made.2.model.pieces.iter().map(|p| p.material.average.map(|x| (x * 100.).round())).collect::<Vec<_>>();
    // The frame keeps its gray, where the whole bake made it white.
    let gray = |made| shades(made).iter().any(|c| (15. ..28.).contains(&c[0]) && c[0] == c[2]);
    assert!(front(&one, "door") > 0.98 && gray(&one) && !gray(&made), "{:?} {:?}", shades(&one), shades(&made));
}

#[test]
fn vertices_can_hold_the_colours_instead() {
    let lab = Lab::new();
    lab.build(json!({"id":"board","source":BOARD,"quality":"draft","views":[]})).unwrap();
    let grid = |n: usize| {
        let p: Vec<_> = (0..=n).flat_map(|j| (0..=n).map(move |i| [i as f64 / n as f64 - 0.5, 0.05, (j as f64 / n as f64 - 0.5) * 0.5])).collect();
        let t: Vec<_> = (0..n * n).flat_map(|k| { let a = k / n * (n + 1) + k % n; [[a, a + n + 1, a + 1], [a + 1, a + n + 1, a + n + 2]] }).collect();
        json!({"mesh":{"positions":p,"triangles":t}})
    };
    let out = lab.put("model.bake", json!({"base":lab.head(),"id":"flat","high":"board","low":grid(12),"to":"vertices"})).unwrap();
    println!("{out:#}");
    let made = asset(&lab, "flat");
    let m = &made.2.model.pieces[0].material;
    assert!(m.texture.is_none() && (0.4..0.7).contains(&m.roughness), "{m:?}");
    let (low, _) = shown(&made, 0);
    for (p, c) in low.positions.iter().zip(&low.colors).filter(|(p, _)| p.x.abs() > 0.1) {
        let want = if p.x < 0. { [0.726, 0.12, 0.12] } else { [0.12, 0.172, 0.726] };
        assert!((0..3).all(|k| (c[k] - want[k]).abs() < 0.06), "{p}: {c:?}");
    }
    let e = lab.put("model.bake", json!({"base":lab.head(),"id":"flat","high":"board","low":grid(2),"to":"vertices","maps":["normal"]})).unwrap_err();
    assert_eq!(code(&e), "bake_target");
}

#[test]
fn a_bake_that_went_wrong_says_where_and_what_to_change() {
    let lab = Lab::new();
    lab.build(json!({"id":"small","source":"part(\"a\", box(0.4, 0.4, 0.4))","quality":"draft","views":[]})).unwrap();
    // Far larger than what it should show, and within the reach of no ray.
    let out = lab.put("model.bake", json!({"base":lab.head(),"id":"big","high":"small","low":{"mesh":ball(8, 1.)},"extrude":0.01,"reach":0.01,"size":512})).unwrap();
    super::tests::keep(&out, "bake_missed");
    println!("{out:#}");
    let codes: Vec<&str> = out["advice"].as_array().unwrap().iter().map(|a| a["code"].as_str().unwrap()).collect();
    assert!(codes.contains(&"missed") && out["advice"][0]["problem"].as_str().unwrap().contains("0.") && out["advice"][0]["fix"].as_str().unwrap().contains("nothing there"), "{codes:?}");
    assert!(out["worst"][0]["share"].as_f64().unwrap() > 0.9 && out["advice"][0]["fix"].is_string());
    // Two sides of the whole, and two places close by.
    assert_eq!(image::image_dimensions(out["previews"][0].as_str().unwrap()).unwrap().1, 4 * 400 + 6);
    let bad = |more: Value| {
        let mut a = json!({"base":lab.head(),"id":"x","high":"small","low":{"mesh":ball(4, 1.)}});
        more.as_object().unwrap().iter().for_each(|(k, v)| a[k] = v.clone());
        code(&lab.put("model.bake", a).unwrap_err())
    };
    for (more, want) in [
        (json!({"id":"small"}), "recipe_model"),
        (json!({"high":"none"}), "unknown_model"),
        (json!({"size":700}), "bake_size"),
        (json!({"maps":["shine"]}), "unknown_map"),
        (json!({"slots":["glass"]}), "unknown_material"),
        (json!({"uv":"paint"}), "bake_uvs"),
        (json!({"to":"faces"}), "bake_target"),
        (json!({"low":{"mesh":ball(4, 1.),"uv":"paint"}}), "unknown_uvs"),
    ] {
        assert_eq!(bad(more.clone()), want, "{more}");
    }
    assert!(levels::wants(&json!([{"triangles":100,"maps":1024}])).unwrap()[0].baked());
}
