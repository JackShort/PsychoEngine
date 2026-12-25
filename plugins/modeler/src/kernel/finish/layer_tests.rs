//! Layers, the masks of the shape that place them, and looking at one alone.
use super::{
    Cache, Only, Options, finish,
    tests::{at, built, light, try_built},
};
use crate::kernel::{doc::Doc, eval, glb, model::Model, recipe};
use serde_json::{Map, json};
use std::sync::Arc;

fn with(only: Option<Only>) -> Options {
    Options { limit: Some(512), only, ..Options::default() }
}
fn sharp(source: &str) -> Model {
    try_built(source, &with(None)).unwrap_or_else(|f| panic!("{f}"))
}
fn fault(source: &str) -> (String, String, Option<u32>) {
    let f = recipe::program(source, &Map::new()).err().unwrap_or_else(|| panic!("{source} is fine"));
    (f.code, format!("{} {}", f.message, f.fix), f.line)
}
/// How bright a white layer on a black material is at points of part 0.
fn white(shape: &str, masks: &str, points: &[[f64; 3]]) -> Vec<f32> {
    let source = format!(
        "const m = material(\"m\", {{ color: \"#000000\", layers: [{{ name: \"white\", color: \"#ffffff\", soft: 1, uneven: 0, {masks} }}] }})\n{shape}"
    );
    let m = sharp(&source);
    points.iter().map(|&p| light(&at(&m, 0, p).0)).collect()
}

#[test]
fn each_mask_finds_its_place() {
    let cube = "part(\"a\", box(0.4, 0.4, 0.4).on([0, 0, 0]), { material: m })";
    let v = white(cube, "on: { edges: mm(20) }", &[[0., 0.397, -0.2], [0., 0.2, -0.2], [0., 0.35, -0.2]]);
    assert!(v[0] > 0.8 && v[1] < 0.01 && v[2] < 0.01, "edges {v:?}");
    let v = white(cube, "except: { edges: mm(20) }", &[[0., 0.397, -0.2], [0., 0.2, -0.2]]);
    assert!(v[0] < 0.2 && v[1] > 0.9, "all but the edges {v:?}");
    let v = white(cube, "on: { slope: \"top\" }", &[[0., 0.4, 0.], [0., 0.2, -0.2]]);
    assert!(v[0] > 0.9 && v[1] < 0.01, "slope {v:?}");
    let v = white(cube, "on: { height: { below: 0.1, width: 0.04 } }", &[[0., 0.05, -0.2], [0., 0.1, -0.2], [0., 0.2, -0.2]]);
    assert!(v[0] > 0.9 && v[1] > 0.1 && v[1] < 0.9 && v[2] < 0.01, "height {v:?}");
    let v = white(cube, "on: { height: { above: 0.3, width: 0.04 } }", &[[0., 0.36, -0.2], [0., 0.2, -0.2]]);
    assert!(v[0] > 0.9 && v[1] < 0.01, "above {v:?}");

    let step = "part(\"a\", union(box(0.6, 0.1, 0.6).on([0, 0, 0]), box(0.2, 0.3, 0.2).on([0, 0.1, 0])), { material: m })";
    let v = white(step, "on: { corners: mm(20) }", &[[0., 0.1, -0.103], [0., 0.1, -0.2], [0., 0.103, -0.1], [0., 0.397, -0.1]]);
    assert!(v[0] > 0.8 && v[1] < 0.01 && v[2] > 0.8 && v[3] < 0.01, "corners {v:?}");
    let well = "part(\"a\", box(0.6, 0.4, 0.6).on([0, 0, 0]).cut(box(0.1, 0.35, 0.1).on([0, 0.1, 0])), { material: m })";
    let v = white(well, "on: { cavities: mm(200) }", &[[0., 0.1, 0.], [0.2, 0.4, 0.]]);
    assert!(v[0] > 0.7 && v[1] < 0.05, "cavities {v:?}");

    let two = "part(\"a\", box(0.6, 0.1, 0.6).on([0, 0, 0]), { material: m })\npart(\"post\", cylinder(0.05, 0.3).on([0, 0.1, 0]))";
    let v = white(two, "on: { near: { part: \"post\", width: mm(60) } }", &[[0., 0.1, -0.06], [0., 0.1, -0.095], [0., 0.1, -0.2]]);
    assert!(v[0] > 0.9 && v[1] > 0.1 && v[1] < 0.9 && v[2] < 0.01, "near {v:?}");
}

/// The bare share along a box's front edge when paint leaves it at `strength`.
fn bare(strength: f64) -> f64 {
    let m = sharp(&format!(
        "const m = material(\"m\", \"steel\", {{ wear: 0, dirt: 0, layers: [{{ preset: \"paint\", color: \"#c03020\", except: {{ edges: {{ width: mm(16), strength: {strength} }} }} }}] }})
part(\"a\", box(0.6, 0.4, 0.4).on([0, 0, 0]), {{ material: m }})"
    ));
    let points: Vec<[f64; 3]> = (0..270).map(|i| [-0.27 + 0.002 * f64::from(i), 0.396, -0.2]).collect();
    points.iter().map(|&p| f64::from(at(&m, 0, p).0.metal)).sum::<f64>() / points.len() as f64
}
#[test]
fn strength_is_the_share_of_an_edge_that_is_bare() {
    let shares = [0., 0.25, 0.5, 0.75, 1.].map(bare);
    println!("{shares:.3?}");
    assert!(shares[0] < 0.01 && shares[4] > 0.97);
    for (s, want) in shares.iter().zip([0., 0.25, 0.5, 0.75, 1.]) {
        assert!((s - want).abs() < 0.17, "{shares:.3?}");
    }
}

const BARREL: &str = include_str!("../../../recipes/barrel.psy");
#[test]
fn a_barrel_wears_through_paint_and_primer_to_steel() {
    let m = sharp(BARREL);
    let look = |p: [f64; 3]| at(&m, 0, p).0;
    // Blue paint on the wall, away from edges, hoops and the sign.
    let wall = look([0.29, 0.44, 0.]);
    assert!(wall.color.z > wall.color.x * 1.5 && wall.metal < 0.05, "{wall:?}");
    let round = |r: f64, y: f64| (0..200).map(move |i| {
        let (s, c) = (f64::from(i) * 0.0314159).sin_cos();
        [r * s, y, r * c]
    });
    // The band around the rim, below its rounded edge.
    let rim: Vec<_> = round(0.295, 0.872).map(look).collect();
    let steel = rim.iter().filter(|s| s.metal > 0.5).count();
    assert!(steel > 40, "{steel} of 200 points on the rim are bare");
    // Dust hides the paint on top.
    let lid: Vec<_> = round(0.2, 0.864).map(look).collect();
    let dusty = lid.iter().filter(|s| s.color.x > s.color.z && s.rough > 0.6).count();
    assert!(dusty > 120, "{dusty} of 200 points on the lid are dusty");
}

fn bytes(doc: &Doc, cache: &mut Cache, options: &Options) -> Vec<u8> {
    let mut m = eval::evaluate(doc, &mut eval::Cache::default()).unwrap().0;
    finish(&mut m, &doc.finish, options, cache).unwrap_or_else(|f| panic!("{f}"));
    glb::write(&m).unwrap()
}
#[test]
fn layers_give_the_same_bytes_cold_warm_and_on_one_thread() {
    let doc = recipe::program(BARREL, &Map::new()).unwrap().doc;
    let (options, mut cache) = (with(None), Cache::default());
    let first = bytes(&doc, &mut cache, &options);
    // Another colour in between, and a picture of one layer.
    let red = recipe::program(&BARREL.replace("#2c5f8f", "#8f2c2c"), &Map::new()).unwrap().doc;
    assert!(bytes(&red, &mut cache, &options) != first);
    assert!(bytes(&doc, &mut cache, &with(Some(Only::Layer("dust".into())))) != first);
    assert!(bytes(&doc, &mut cache, &options) == first, "warm");
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    assert!(pool.install(|| bytes(&doc, &mut Cache::default(), &options)) == first, "one thread");
    // A wider mask is a new one, also when everything else is known.
    let wide = recipe::program(&BARREL.replace("mm(14)", "mm(30)"), &Map::new()).unwrap().doc;
    assert!(bytes(&wide, &mut cache, &options) == bytes(&wide, &mut Cache::default(), &options));
}

/// A store that says what was asked of it.
#[derive(Default)]
struct Shelf(std::sync::Mutex<(std::collections::HashMap<(String, Vec<u8>), Vec<u8>>, [usize; 2])>);
impl crate::kernel::keep::Keep for Shelf {
    fn get(&self, kind: &str, from: &[u8]) -> Option<Vec<u8>> {
        let mut all = self.0.lock().unwrap();
        let found = all.0.get(&(kind.to_owned(), from.to_vec())).cloned();
        all.1[usize::from(found.is_none())] += 1;
        found
    }
    fn put(&self, kind: &str, from: &[u8], made: Vec<u8>) {
        self.0.lock().unwrap().0.insert((kind.to_owned(), from.to_vec()), made);
    }
}
#[test]
fn what_another_command_kept_gives_the_same_bytes() {
    // The floor repeats its images, and the barrel has layers with masks.
    let source = format!("{BARREL}\npart(\"floor\", box(9, 0.1, 9).on([0, -0.2, 0]), {{ material: material(\"slab\", \"concrete\", {{ dirt: 0.4 }}) }})");
    let shelf = Arc::new(Shelf::default());
    let build = |source: &str| {
        let doc = recipe::program(source, &Map::new()).unwrap().doc;
        shelf.0.lock().unwrap().1 = [0; 2];
        let mut cache = Cache { store: Some(shelf.clone()), ..Cache::default() };
        let made = bytes(&doc, &mut cache, &with(None));
        assert!(made == bytes(&doc, &mut Cache::default(), &with(None)), "{source}");
        shelf.0.lock().unwrap().1
    };
    let [none, all] = build(&source);
    assert!(none == 0 && all > 3, "{all}");
    assert_eq!(build(&source), [all, 0]);
    assert_eq!(build(&source.replace("#2c5f8f", "#8f2c2c")), [all, 0], "a colour");
    assert_eq!(build(&source.replace("edges: { width: mm(14)", "edges: { width: mm(30)")), [all - 1, 1], "one mask leaves the others");
    assert_eq!(build(&source.replace("box(9, ", "box(8, ")), [0, all], "a shape");
}

#[test]
fn one_layer_or_mask_can_be_seen_alone() {
    let see = |only: Only| try_built(BARREL, &with(Some(only)));
    let dust = see(Only::Mask("drum.dust".into())).unwrap();
    let (lid, wall) = ([0.1, 0.864, 0.], [0.29, 0.44, 0.]);
    assert!(light(&at(&dust, 0, lid).0) > 0.3 && light(&at(&dust, 0, wall).0) < 0.03);
    let coat = see(Only::Layer("coat".into())).unwrap();
    let s = at(&coat, 0, wall).0;
    assert!(s.color.z > s.color.x * 1.5, "{s:?}");
    let base = see(Only::Layer("drum.base".into())).unwrap();
    assert!(at(&base, 0, wall).0.metal > 0.9);
    // Masks of the shape need no recipe at all.
    let edges = try_built("part(\"a\", box(0.4, 0.4, 0.4), { material: material(\"m\", \"brick\") })", &with(Some(Only::Mask("edges".into())))).unwrap();
    assert!(light(&at(&edges, 0, [0., 0.199, -0.2]).0) > 0.5 && light(&at(&edges, 0, [0., 0., -0.2]).0) < 0.03);
    let f = see(Only::Layer("dirt".into())).unwrap_err();
    assert!(f.code == "unknown_layer" && f.message.contains("drum.primer") && f.message.contains("drum.dust"), "{f}");
    assert!(see(Only::Layer("edges".into())).unwrap_err().fix.contains("mask"));
}

#[test]
fn mistakes_in_a_layer_are_named_with_their_line() {
    let of = |layer: &str| fault(&format!("const x = 1\nmaterial(\"m\", \"steel\", {{ layers: [{layer}] }})\npart(\"a\", box(1, 1, 1))"));
    for (layer, code, words) in [
        ("{ name: \"coat\", preset: \"paint\", except: { edges: 6 } }", "out_of_range", &["layer \"coat\"", "edges"][..]),
        ("{ name: \"coat\", preset: \"paint\", except: { edge: mm(6) } }", "unknown_option", &["layer \"coat\"", "edges"]),
        ("{ name: \"coat\", preset: \"paint\", on: { height: { width: 0.1 } } }", "missing_argument", &["layer \"coat\"", "above or below"]),
        ("{ name: \"coat\", preset: \"paint\", amount: 2 }", "out_of_range", &["layer \"coat\"", "amount"]),
        ("{ name: \"coat\", on: { slope: \"top\" } }", "missing_argument", &["layer \"coat\"", "preset"]),
        ("{ preset: \"glass\" }", "unknown_value", &["glass"]),
        ("{ preset: \"paint\" }, { preset: \"paint\" }", "duplicate_name", &["paint_2"]),
        ("{ name: \"a\", color: \"#fff\", on: { near: { part: \"lid\", width: mm(20) } } }", "unknown_part", &["layer \"a\"", "lid"]),
    ] {
        let (c, text, line) = of(layer);
        assert_eq!(c, code, "{text}");
        assert!(words.iter().all(|w| text.contains(w)), "{words:?}: {text}");
        assert_eq!(line, Some(2), "{text}");
    }
    let many = ["{ color: \"#ffffff\" }"; 7].join(", ");
    assert!(of(&many).1.contains("limit is 6"));
}
#[test]
fn a_document_from_elsewhere_is_checked_too() {
    let refused = |layers: serde_json::Value| {
        let mut doc = recipe::program("part(\"a\", box(1, 1, 1), { material: material(\"m\", \"steel\") })", &Map::new()).unwrap().doc;
        doc.materials[0].settings.insert("layers".into(), layers);
        let mut m = eval::evaluate(&doc, &mut eval::Cache::default()).unwrap().0;
        *finish(&mut m, &doc.finish, &with(None), &mut Cache::default()).unwrap_err()
    };
    let edges = |w: f64| json!({"name":format!("l{w}"),"color":"#ffffff","on":{"edges":{"width":w}}});
    assert_eq!(refused(json!(5)).code, "wrong_type");
    assert_eq!(refused(vec![edges(0.01); 7].into()).code, "too_many_layers");
    let f = refused(json!([{"name":"dust","on":{"near":{"part":"b","width":0.1}}}]));
    assert!(f.code == "bad_mask" && f.message.contains("dust") && f.message.contains("\"b\""), "{f}");
    assert!(refused(json!([{"name":"dust","on":{"wind":0.1}}])).message.contains("slope"));
    assert!(refused(json!([edges(900.)])).message.contains("width is 900"));
    // Nine widths over two materials would be nine measurements.
    let list: Vec<_> = (1..=5).map(|i| json!({"name":format!("l{i}"),"on":{"edges":{"width":0.01 * f64::from(i)},"corners":{"width":0.01 * f64::from(i)}}})).collect();
    let f = refused(json!(list));
    assert!(f.code == "too_many_masks" && f.message.contains("\"l5\""), "{f}");
}
#[test]
fn a_layer_that_shows_nowhere_is_reported() {
    let advice = |on: &str| {
        sharp(&format!("part(\"a\", box(0.2, 0.2, 0.2), {{ material: material(\"m\", \"steel\", {{ layers: [{{ name: \"moss\", color: \"#406020\", on: {on} }}] }}) }})")).finish.as_ref().unwrap().advice()
    };
    assert!(advice("{ corners: mm(10) }").is_some_and(|a| a.contains("\"moss\"") && a.contains("m.moss")));
    assert_eq!(advice("{ edges: mm(10) }"), None);
}

#[test]
fn masks_are_exported_only_when_asked_for() {
    let shape = "part(\"a\", union(box(0.6, 0.1, 0.6).on([0, 0, 0]), box(0.2, 0.3, 0.2).on([0, 0.1, 0])), { material: material(\"m\", \"steel\") })";
    let textures = |m: &Model| {
        let glb = glb::write(m).unwrap();
        let n = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let v: serde_json::Value = serde_json::from_slice(&glb[20..20 + n]).unwrap();
        (v["textures"].as_array().unwrap().len(), v["materials"][0]["extras"]["modeler"]["masks"].clone())
    };
    let plain = built(shape);
    assert!(plain.finish.as_ref().unwrap().masks().is_none());
    let (count, none) = textures(&plain);
    assert!(none.is_null());
    let m = sharp(&format!("{shape}\nfinish({{ masks: {{ edges: mm(20), corners: mm(20), cavities: mm(20) }} }})"));
    let (more, at_) = textures(&m);
    assert_eq!(more, count + 1);
    assert_eq!(at_["channels"].as_array().unwrap().len(), 4);
    // Read the image back at points of the model.
    let f = m.finish.as_ref().unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(f.masks().unwrap())).read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let size = reader.next_frame(&mut data).unwrap().width as usize;
    let read = |p: [f64; 3]| {
        let uv = super::tests::place(&m, 0, p).0;
        let [x, y] = uv.map(|x| ((x * size as f32) as usize).min(size - 1));
        let i = (y * size + x) * 4;
        [0, 1, 2, 3].map(|k| f32::from(data[i + k]) / 255.)
    };
    let [edge, corner, height, up] = read([0., 0.397, -0.1]);
    assert!(edge > 0.8 && corner < 0.1 && (height - 0.99).abs() < 0.03 && up < 0.05, "{edge} {corner} {height} {up}");
    let [edge, corner, height, up] = read([0., 0.1, -0.104]);
    assert!(edge < 0.1 && corner > 0.8 && (height - 0.25).abs() < 0.03 && up > 0.95, "{edge} {corner} {height} {up}");
}
#[test]
fn a_wide_wall_that_can_not_repeat_says_why() {
    let house = |look: &str, finish: &str| {
        let m = sharp(&format!("part(\"wall\", box(9, 6, 9), {{ material: material(\"m\", \"brick\", {{ {look} }}) }})\nfinish({{ {finish} }})"));
        let f = m.finish.as_ref().unwrap();
        (f.tiles.len(), f.advice().unwrap_or_default())
    };
    let (tiles, plain) = house("dirt: 0.3", "");
    assert!(tiles > 0 && !plain.contains("shared image"), "{plain}");
    let (tiles, why) = house("layers: [{ color: \"#406030\", on: { slope: \"top\" } }]", "");
    assert!(tiles == 0 && why.contains("\"m\"") && why.contains("Layers"), "{why}");
    assert!(house("dirt: 0.3", "masks: true").1.contains("Exported masks"));
}

/// Equal parts share texels, but not where their places make a difference. In
/// each case parts `low` and `high` are equal, and only one is white at `p`.
/// Only a part with a joint has a place of its own, so only those can share.
const HUNG: &str = "const hung = (name, y) => part(name, box(0.4, 0.4, 0.2).on([0, y, 0]), { material: m, joint: slider({ axis: \"x\", at: [0, y + 0.2, 0], limits: [0, 0.1] }) })";

#[test]
fn equal_parts_differ_where_their_place_does() {
    let post = "part(\"post\", box(0.05, 0.05, 0.05).move([0, 1.2, -0.125]), { parent: \"high\" })";
    let shelf = "part(\"roof\", box(0.6, 0.02, 0.6).on([0, 1.22, -0.4]), { parent: \"high\" })\npart(\"floor\", box(0.6, 0.02, 0.6).on([0, 1.16, -0.4]), { parent: \"high\" })";
    let cases = [
        ("height", "", "on: { height: { below: 0.7 } }", [1., 0.]),
        ("not", "", "except: { height: { below: 0.7 } }", [0., 1.]),
        ("near", post, "on: { near: { part: \"post\", width: mm(150) } }", [0., 1.]),
        ("cavities", shelf, "on: { cavities: mm(200) }", [0., 1.]),
    ];
    for (name, more, masks, want) in cases {
        for order in ["hung(\"low\", 0)\nhung(\"high\", 1)", "hung(\"high\", 1)\nhung(\"low\", 0)"] {
            // Whichever comes first, each has its own look.
            let m = sharp(&format!(
                "const m = material(\"m\", {{ color: \"#000000\", layers: [{{ name: \"white\", color: \"#ffffff\", soft: 1, uneven: 0, {masks} }}] }})\n{HUNG}\n{order}\n{more}"
            ));
            for (part, want) in ["low", "high"].iter().zip(want) {
                let i = m.parts.iter().position(|p| p.name == *part).unwrap();
                let got = light(&at(&m, i, [0.05, 0., -0.1]).0);
                assert!((got - want).abs() < 0.35, "{name}, {order}: {part} is {got}, not {want}");
            }
        }
    }
}
/// The dirt on the ground, and the shade of what is fixed to one of two.
#[test]
fn equal_parts_have_their_own_dirt_and_shade() {
    let m = sharp(&format!("const m = material(\"m\", \"plaster\", {{ dirt: 1, wear: 0 }})\n{HUNG}\nhung(\"low\", 0)\nhung(\"high\", 1)"));
    let mean = |i: usize| (0..40).map(|k| light(&at(&m, i, [-0.19 + 0.0095 * f64::from(k), -0.17, -0.1]).0)).sum::<f32>() / 40.;
    assert!(mean(0) < mean(1) * 0.8, "the foot at the ground is {}, the other {}", mean(0), mean(1));

    let shed = |more: &str| {
        let m = sharp(&format!("const m = material(\"m\", \"plastic\", {{ dirt: 0 }})\n{HUNG}\nhung(\"a\", 1)\nhung(\"b\", 2)\n{more}"));
        let f = m.finish.as_ref().unwrap();
        (f.uvs[0] == f.uvs[1], at(&m, 0, [0., 0.2, 0.]).0.occlusion, at(&m, 1, [0., 0.2, 0.]).0.occlusion)
    };
    let (shared, a, b) = shed("");
    assert!(shared && a > 0.9 && b > 0.9, "{shared} {a} {b}");
    let (shared, a, b) = shed("part(\"roof\", box(0.8, 0.02, 0.8).on([0, 2.44, 0]), { parent: \"b\" })");
    assert!(!shared && a > 0.9 && b < 0.6, "{shared} {a} {b}");
}
/// The last digits of the points hang on where a part is, and with them hung
/// whether two parts shared, and so the size of the texture.
#[test]
fn equal_parts_share_at_any_height() {
    let mut first = None;
    for y in [0.7, 0.3 + 0.6, 1.1, 1.7000000001, 2.3, 3.1] {
        let m = built(&format!("const s = cylinder(0.11, 0.13).cut(box(0.07, 0.3, 0.05))
const m = material(\"m\", \"steel\", {{ layers: [{{ preset: \"rust\", on: {{ height: {{ below: 0.4 }}, edges: mm(5) }} }}] }})
const hung = (name, x, y) => part(name, s.on([x, y, 0]), {{ material: m, joint: spin({{ axis: \"y\", at: [x, y, 0] }}) }})
hung(\"a\", 0, 0.6)
hung(\"b\", 1, {y})
part(\"foot\", box(1, 0.05, 1).on([0, 0, 0]))"));
        let f = m.finish.as_ref().unwrap();
        assert!(f.uvs[0] == f.uvs[1], "at {y}");
        assert_eq!(f.wanted, *first.get_or_insert(f.wanted), "at {y}");
    }
}
