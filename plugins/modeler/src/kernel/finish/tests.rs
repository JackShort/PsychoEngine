use super::*;
use crate::kernel::{
    eval, glb,
    preview::{self, Lens, Shot},
    recipe,
};
use glam::DVec3;

pub(super) fn try_built(source: &str, options: &Options) -> Result<Model> {
    let doc = recipe::program(source, &Map::new()).unwrap_or_else(|f| panic!("{f}")).doc;
    let (mut model, _) = eval::evaluate(&doc, &mut eval::Cache::default())?;
    finish(&mut model, &doc.finish, options, &mut Cache::default())?;
    Ok(model)
}
fn small() -> Options {
    Options { limit: Some(256), ..Options::default() }
}
pub(super) fn built(source: &str) -> Model {
    try_built(source, &small()).unwrap_or_else(|f| panic!("{f}"))
}
/// The surface at the point of a part nearest to `p`, and the texture's right
/// and up there in part space.
pub(super) fn at(model: &Model, part: usize, p: [f64; 3]) -> (Sample, DVec3, DVec3) {
    let (uv, right, up) = place(model, part, p);
    (model.finish.as_ref().unwrap().sample(uv, 1.), right, up)
}
/// Where that point lies in the texture, with the same two directions.
pub(super) fn place(model: &Model, part: usize, p: [f64; 3]) -> ([f32; 2], DVec3, DVec3) {
    let (f, solid, p) = (model.finish.as_ref().unwrap(), &model.parts[part].solid, DVec3::from(p));
    let mut best = (f64::INFINITY, None);
    for (t, uv) in f.uvs[part].iter().enumerate() {
        let [a, b, c] = solid.corners(t);
        let n = (b - a).cross(c - a);
        let q = p - n * ((p - a).dot(n) / n.length_squared());
        let w = [(c - b).cross(q - b), (a - c).cross(q - c), (b - a).cross(q - a)].map(|x| x.dot(n) / n.length_squared());
        if w.iter().all(|w| *w > -1e-6) && q.distance(p) < best.0 {
            let uv = uv.map(|x| glam::Vec2::from_array(x).as_dvec2());
            let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
            let det = d1.perp_dot(d2);
            let right = ((b - a) * d2.y - (c - a) * d1.y) / det;
            let down = ((c - a) * d1.x - (b - a) * d2.x) / det;
            best = (q.distance(p), Some((uv[0] * w[0] + uv[1] * w[1] + uv[2] * w[2], right.normalize(), -down.normalize())));
        }
    }
    let (uv, right, up) = best.1.unwrap();
    (uv.as_vec2().to_array(), right, up)
}
pub(super) fn light(s: &Sample) -> f32 {
    s.color.element_sum() / 3.
}

/// Every pattern counts on from its seed.
#[test]
fn a_seed_can_be_any_whole_number() {
    let presets = ["steel", "stainless", "gunmetal", "iron", "aluminium", "titanium", "chrome", "silver", "brass", "bronze", "copper", "gold", "rust", "paint",
        "plastic", "rubber", "carbon", "wood", "oak", "walnut", "leather", "fabric", "glass", "ceramic", "concrete", "stone", "brick", "skin", "bone", "plaster",
        "rooftile", "foliage"];
    let built = |seed: &str| {
        let parts: String = presets.iter().enumerate().map(|(i, p)| format!(
            "part(\"p{i}\", box(0.8, 0.1, 0.4).move([{i}, 0, 0]), {{ material: material(\"{p}_\", \"{p}\", {{ seed: {seed}, wear: 0.6, dirt: 0.6, relief: \"cast\",
                layers: [{{ preset: \"{p}\", seed: {seed}, wear: 0.5, on: {{ edges: mm(20) }} }}] }}) }})\n")).collect::<String>().replace("preset: \"glass\"", "preset: \"paint\"");
        let m = try_built(&parts, &Options { limit: Some(128), ..Options::default() }).unwrap_or_else(|f| panic!("{seed}: {f}"));
        m.finish.as_ref().unwrap().dressing("x").textures[0].clone()
    };
    let seeds = ["1", "2", "542381", "4294967295", "4294967297", "9007199254740991", "1e300"];
    let all: Vec<_> = seeds.iter().map(|s| built(s)).collect();
    for (i, a) in all.iter().enumerate() {
        assert!(all[..i].iter().all(|b| a != b), "{} looks like an earlier one", seeds[i]);
    }
}
/// A pattern much finer than the part it lies on.
#[test]
fn a_tiny_pattern_on_a_huge_part_is_fine() {
    for preset in ["brick", "wood", "stone", "fabric", "leather"] {
        for repeat in [true, false] {
            let source = format!("part(\"a\", box(9000, 9000, 9000), {{ material: material(\"m\", \"{preset}\", {{ scale: 1e-9, wear: 1, dirt: 1 }}) }})\nfinish({{ repeat: {repeat} }})");
            try_built(&source, &Options { limit: Some(64), ..Options::default() }).unwrap();
        }
    }
}
/// The size may depend on nothing but the recipe, and a small edit should
/// rarely move it, though it may repack the whole texture.
#[test]
fn small_edits_do_not_flip_the_texture_size() {
    let options = Options { limit: Some(64), ..Options::default() };
    let wanted = |long: f64, pegs: usize, cache: &mut Cache| {
        let pegs: String = (0..pegs).map(|i| format!("part(\"peg_{i}\", cylinder({{ radius: 0.004, height: 0.02 }}).at([{}, 0.06, 0]))\n", 0.015 * i as f64)).collect();
        let doc = recipe::program(&format!("part(\"bar\", box({long}, 0.05, 0.05).on([0, 0, 0]), {{ material: material(\"m\", \"plastic\") }})\n{pegs}"), &Map::new()).unwrap().doc;
        let (mut model, _) = eval::evaluate(&doc, &mut eval::Cache::default()).unwrap();
        finish(&mut model, &doc.finish, &options, cache).unwrap();
        model.finish.unwrap().wanted
    };
    let mut warm = Cache::default();
    let mut sizes = vec![];
    for i in 0..60 {
        let long = 0.05 + 0.005 * f64::from(i);
        let size = wanted(long, i as usize % 4, &mut warm);
        assert_eq!(size, wanted(long, i as usize % 4, &mut Cache::default()), "{long}");
        sizes.push(size);
    }
    let flips = sizes.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(flips <= 3, "{flips} changes: {sizes:?}");
}
/// Only what the texture has to hold counts towards its size.
#[test]
fn faces_that_need_no_texture_ask_for_no_texels() {
    let wanted = |slab: &str| {
        let source = format!("part(\"slab\", box(0.5, 0.05, 0.5).on([0, 0, 0]), {{ material: {slab}, decals: [{{ text: \"FINE PRINT\", at: \"top\", size: 0.004 }}] }})
part(\"knob\", sphere(0.02).at([0, 0.07, 0]), {{ material: material(\"m\", \"plastic\"), parent: \"slab\" }})");
        built(&source).finish.as_ref().unwrap().wanted
    };
    let bare = wanted("material(\"s\", \"glass\")");
    assert_eq!(wanted("material(\"s\", { shared: \"x\" })"), bare);
    assert!(bare < wanted("material(\"s\", \"plastic\")"), "{bare}");
}
#[test]
fn every_preset_a_recipe_can_name_has_its_own_surface() {
    let prelude = include_str!("../recipe/prelude/model.psy");
    let list = prelude.split("const PRESETS = [").nth(1).unwrap().split(']').next().unwrap();
    let names: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    assert_eq!(names, FAMILIES.map(|f| f.0));
    let mut seen: Vec<(Vec<u8>, &str)> = vec![];
    for name in names {
        let options = Options { limit: Some(64), ..Options::default() };
        let m = try_built(&format!("part(\"a\", box(0.3, 0.3, 0.3), {{ material: material(\"m\", \"{name}\") }})"), &options).unwrap();
        let Some(f) = &m.finish else {
            assert_eq!(name, "glass", "only glass goes without");
            continue;
        };
        let d = f.dressing("");
        let all = d.textures.concat();
        if let Some(twin) = seen.iter().find(|s| s.0 == all) {
            panic!("{name} looks like {}", twin.1);
        }
        for y in 0..16 {
            for x in 0..16 {
                let s = f.sample([x as f32 / 16., y as f32 / 16.], 4.);
                assert!(s.color.max_element() <= 1. && s.color.min_element() >= 0.002, "{name} {s:?}");
                assert!((0.03..=1.).contains(&s.rough) && s.normal.z > 0.3, "{name} {s:?}");
            }
        }
        seen.push((all, name));
    }
}

const BOX: &str = "part(\"a\", box(0.4, 0.4, 0.4).bevel(\"all\", 0.006).on([0, 0, 0]), { material: material(\"m\", \"paint\", { color: \"#204080\", WEAR }) })";

#[test]
fn wear_bares_edges_before_faces_and_none_means_clean() {
    let bare = |wear: &str| {
        let m = built(&BOX.replace("WEAR", wear));
        let part = |points: &[[f64; 3]]| points.iter().filter(|&&p| at(&m, 0, p).0.metal > 0.3).count() as f64 / points.len() as f64;
        let edge: Vec<_> = (0..90).map(|i| [-0.18 + 0.004 * i as f64, 0.397, -0.197]).collect();
        let face: Vec<_> = (0..400).map(|i| [-0.15 + 0.015 * (i % 20) as f64, 0.05 + 0.015 * (i / 20) as f64, -0.2]).collect();
        (part(&edge), part(&face))
    };
    assert_eq!(bare("wear: 0, dirt: 0"), (0., 0.));
    let (used, old) = (bare("wear: 0.5, dirt: 0"), bare("wear: 1, dirt: 0"));
    println!("used {used:?} old {old:?}");
    assert!(used.0 > 0.1 && used.0 > used.1 * 3. && old.0 > used.0 && old.1 >= used.1);
    // Clean paint is one colour all over.
    let m = built(&BOX.replace("WEAR", "wear: 0, dirt: 0"));
    let list: Vec<f32> = (0..100).map(|i| light(&at(&m, 0, [-0.18 + 0.0036 * i as f64, 0.02 + 0.0036 * i as f64, -0.2]).0)).collect();
    let (lo, hi) = (list.iter().copied().fold(1., f32::min), list.iter().copied().fold(0., f32::max));
    assert!(hi / lo < 1.12, "{lo} to {hi}");
}

/// How much the lightness varies along lines on a leaning board, whose edge
/// and groove cross the rows of texels. A share of the clean lightness.
fn along(deep: f64, bevel: f64, wear: f64, dirt: f64, line: impl Fn(f64) -> [f64; 3]) -> (f32, f32) {
    let m = try_built(
        &format!(
            "const board = extrude([[-0.5, 0], [0.5, 0], [0.42, 1.6], [-0.42, 1.6]], {deep}, {{ axis: \"z\" }})
part(\"a\", board.bevel(\"convex\", {bevel}).cut(extrude([[-0.2, 0.2], [0.2, 0.2], [0.13, 1.4], [-0.13, 1.4]], {deep} * 0.2, {{ axis: \"z\" }}).move([0, 0, -{deep} / 2]), \"groove\"), {{ material: material(\"m\", \"paint\", {{ color: \"#c03020\", wear: {wear}, dirt: {dirt} }}) }})"
        ),
        &Options::default(),
    )
    .unwrap();
    let list: Vec<f32> = (0..800).map(|i| light(&at(&m, 0, line(i as f64 / 799.)).0)).collect();
    let mean = list.iter().sum::<f32>() / 800.;
    let spread = (list.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / 800.).sqrt();
    (mean, spread / mean)
}

#[test]
fn a_line_thinner_than_a_texel_is_faint_and_even() {
    let edge = |deep: f64, bevel: f64| move |t: f64| { let y = 0.1 + 1.4 * t; [0.5 - 0.05 * y - bevel * 0.3, y, -deep / 2. + bevel * 0.3] };
    let groove = |deep: f64| move |t: f64| { let y = 0.3 + t; [0.2 - 0.07 * (y - 0.2) / 1.2 - 0.0005, y, -deep * 0.4] };
    // Texels are 2.4 mm wide. A board has room for bites along its edge, a
    // lath only for a line.
    let edges = |deep: f64, wear: f64| [0.001, deep * 0.2].map(|bevel| along(deep, bevel, wear, 0., edge(deep, bevel)).1);
    let ([thin, wide], [lath, round]) = (edges(0.1, 0.15), edges(0.012, 0.15));
    let dirty = [0.15, 0.4].map(|dirt| along(0.1, 0.001, 0., dirt, groove(0.1)).1);
    println!("board {thin} {wide}, lath {lath} {round}, groove {dirty:?}");
    assert!(thin < 0.08 && lath < 0.05 && lath < round);
    assert!(dirty[0] < 0.04 && dirty[1] < 0.08);
}

#[test]
fn wear_leaves_shallow_edges_and_tubes_alone() {
    // A roof that turns by 25 degrees at its ridge and 90 at its front.
    let m = try_built(
        "const m = material(\"m\", \"paint\", { color: \"#204080\", wear: 0.4, dirt: 0 })
part(\"roof\", extrude([[-0.5, 0], [0.5, 0], [0.5, 0.3], [0, 0.41], [-0.5, 0.3]], 0.6, { axis: \"z\" }), { material: m })
part(\"tube\", cylinder(0.02, 0.8).move([0, 1, 0]), { material: m })",
        &Options::default(),
    )
    .unwrap();
    let bare = |part: usize, f: &dyn Fn(f64) -> [f64; 3]| (0..200).filter(|&i| at(&m, part, f(i as f64 / 199. - 0.5)).0.metal > 0.3).count() as f64 / 200.;
    let ridge = bare(0, &|t| [0.002, 0.409, t * 0.5]);
    let front = bare(0, &|t| [t * 0.9, 0.002, -0.3]);
    let tube = bare(1, &|t| [0., 1. + t * 0.7, -0.02]);
    println!("ridge {ridge} front {front} tube {tube}");
    assert!(ridge == 0. && tube == 0. && front > 0.05);
}

#[test]
fn dirt_fades_out_without_specks() {
    let m = built("part(\"a\", box(0.6, 0.4, 0.6).cut(box(0.5, 0.3, 0.5).move([0, 0.1, 0])).on([0, 0, 0]), { material: material(\"m\", \"plastic\", { color: \"#d07020\", wear: 0, dirt: 0.4 }) })");
    // Across the floor of an open box, from its middle into a corner.
    let row = |z: f64| -> Vec<f32> { (0..60).map(|i| light(&at(&m, 0, [0.0042 * i as f64, 0.15, z]).0)).collect() };
    let rows: Vec<Vec<f32>> = (0..20).map(|k| row(-0.1 + 0.01 * k as f64)).collect();
    let mean = |a: usize, b: usize| rows.iter().flat_map(|r| &r[a..b]).sum::<f32>() / (20 * (b - a)) as f32;
    let (open, near, corner) = (mean(0, 20), mean(35, 50), mean(58, 60));
    let jump = rows.iter().flat_map(|r| r[..55].windows(2)).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max) / open;
    println!("open {open} near {near} corner {corner} jump {jump}");
    assert!(corner < near && near < open && corner < open * 0.75 && jump < 0.15);
}

#[test]
fn dirt_gathers_in_corners_and_by_the_ground() {
    let m = built(
        "const m = material(\"m\", \"plastic\", { color: \"#e0e0e0\", wear: 0, dirt: 0.5 })
const slab = box(0.6, 0.05, 0.6).on([0, 0.4, 0])
part(\"a\", union(slab, box(0.2, 0.4, 0.2).on(slab, { gap: -0.01 }), box(0.1, 0.42, 0.1).on([0, 0, 0])), { material: m })",
    );
    let mean = |y: f64, z: f64| (0..60).map(|i| light(&at(&m, 0, [-0.045 + 0.0015 * i as f64, y, z]).0)).sum::<f32>() / 60.;
    let (low, high) = (mean(0.01, -0.05), mean(0.25, -0.05));
    let (corner, open) = (mean(0.453, -0.1), mean(0.75, -0.1));
    println!("low {low} high {high} corner {corner} open {open}");
    assert!(low < high * 0.8 && corner < open * 0.8);
}

#[test]
fn decals_land_where_they_are_put() {
    let source = "const m = material(\"m\", \"paint\", { color: \"#101010\", wear: 0, dirt: 0 })
part(\"a\", box(0.4, 0.4, 0.4), { material: m, decals: [
  { sign: \"stripe\", at: \"front\", size: [0.2, 0.02], offset: [0.05, 0.1], color: \"#ff0000\" },
  { text: \"L\", at: \"right\", size: 0.2, color: \"#00ff00\", glow: \"#00ff00\", strength: 3 },
  { sign: \"stripe\", at: \"top\", size: [0.2, 0.1], depth: 0.004 },
] })";
    let m = built(source);
    let color = |p: [f64; 3]| at(&m, 0, p).0.color;
    // Seen from the front, right is -X.
    assert!(color([-0.05, 0.1, -0.2]).x > 0.6 && color([-0.14, 0.1, -0.2]).x > 0.6);
    assert!(color([0.06, 0.1, -0.2]).x < 0.05 && color([-0.05, -0.1, -0.2]).x < 0.05 && color([-0.05, 0.1, 0.2]).x < 0.05);
    // An L has its foot at the bottom, to the right of its stem. From the
    // right side, right is -Z or +Z, whichever the frame says.
    let f = m.parts[0].decals[1].frame;
    let green = |right: f64, up: f64| at(&m, 0, (f.point + f.u * right + f.v * up).to_array()).0;
    assert!(green(-0.057, 0.05).color.y > 0.5 && green(0.03, -0.085).color.y > 0.5 && green(0.03, 0.05).color.y < 0.05);
    assert!(green(-0.057, 0.05).glow.y > 2. && green(0.03, 0.05).glow == Vec3::ZERO);
    let file = String::from_utf8_lossy(&glb::write(&m).unwrap()).into_owned();
    assert!(file.contains("\"emissiveTexture\"") && file.contains("\"emissiveStrength\":3"));
    // The rim of a sunk place leans into it.
    let lean = |x: f64| {
        let (s, right, up) = at(&m, 0, [x, 0.2, 0.]);
        (right * f64::from(s.normal.x) + up * f64::from(s.normal.y)).x
    };
    assert!(lean(-0.1) > 0.2 && lean(0.1) < -0.2 && lean(0.).abs() < 0.05, "{} {} {}", lean(-0.1), lean(0.), lean(0.1));
}

#[test]
fn a_picture_comes_with_the_model_or_is_missed() {
    let source = "part(\"a\", box(0.4, 0.4, 0.4), { material: material(\"m\", \"paint\", { wear: 0, dirt: 0 }), decals: [{ image: \"logo.png\", at: \"front\", size: 0.2 }] })";
    let f = try_built(source, &small()).unwrap_err();
    assert!(f.code == "decal_image" && f.message.contains("logo.png") && f.part.as_deref() == Some("a"), "{f:?}");
    // Red above, blue and half clear below.
    let mut png = vec![];
    let mut e = png::Encoder::new(&mut png, 2, 2);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&[255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0]).unwrap();
    let m = try_built(source, &Options { images: [("logo.png".into(), png)].into(), ..small() }).unwrap();
    let (top, low) = (at(&m, 0, [0., 0.05, -0.2]).0.color, at(&m, 0, [0., -0.05, -0.2]).0.color);
    assert!(top.x > 0.7 && top.y < 0.05 && low.y > 0.2 && (low.z - low.x).abs() < 0.1, "{top} {low}");
    let broken = Options { images: [("logo.png".into(), b"no".to_vec())].into(), ..small() };
    assert_eq!(try_built(source, &broken).unwrap_err().code, "decal_image");
}

#[test]
fn the_same_model_bakes_the_same_on_any_number_of_threads() {
    let source = include_str!("../../../recipes/crate.psy");
    let bake = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| glb::write(&built(source)).unwrap())
    };
    assert!(bake(1) == bake(5));
}

#[test]
fn a_new_color_reuses_the_shape_and_changes_nothing_else() {
    let one = BOX.replace("WEAR", "wear: 0.6");
    let doc = |s: &str| recipe::program(s, &Map::new()).unwrap().doc;
    let mut cache = Cache::default();
    let mut bake = |s: &str| {
        let doc = doc(s);
        let (mut m, _) = eval::evaluate(&doc, &mut eval::Cache::default()).unwrap();
        finish(&mut m, &doc.finish, &small(), &mut cache).unwrap();
        glb::write(&m).unwrap()
    };
    let two = one.replace("204080", "802040");
    let first = bake(&one);
    assert!(bake(&two) == glb::write(&built(&two)).unwrap());
    assert!(bake(&one) == first && bake(&two) != first);
}

#[test]
fn a_bulb_glows_through_its_glass() {
    let source = "const glass = material(\"glass\")
const lit = material(\"bulb\", { color: \"#fff1d0\", glow: \"#ffd080\", strength: 6 })
const shade = part(\"shade\", tube(0.1, 0.004, 0.2), { material: glass })
part(\"bulb\", sphere(0.04), { material: lit, parent: shade })
part(\"foot\", cylinder(0.12, 0.02).under(shade), { material: material(\"brass\") })";
    let m = built(source);
    let shot = Shot { lens: Lens::Front, ..Shot::default() };
    let p = preview::sheet(&m, &[shot], [160, 160], &[]).unwrap();
    // Behind the glass is a patch brighter than the wall, which is under 200.
    let bright = p.rgba.chunks(4).filter(|c| c[0] > 215 && c[1] > 215).count();
    assert!(bright > 200, "{bright} bright pixels");
    let file = glb::write(&m).unwrap();
    let text = String::from_utf8_lossy(&file);
    let json: Value = serde_json::from_str(text[text.find('{').unwrap()..text.find("BIN\0").map_or(text.len(), |_| text.len())].split("BIN\0").next().map(|s| s.trim_end_matches(|c: char| c != '}')).unwrap()).unwrap();
    let find = |n: &str| json["materials"].as_array().unwrap().iter().find(|m| m["name"] == n).unwrap().clone();
    let (glass, bulb, brass) = (find("glass"), find("bulb"), find("brass"));
    assert!(glass["extensions"]["KHR_materials_transmission"]["transmissionFactor"].as_f64().unwrap() > 0.8);
    assert!(glass.get("normalTexture").is_none() && glass["pbrMetallicRoughness"].get("baseColorTexture").is_none(), "glass stays clear");
    assert_eq!(bulb["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"], 6.);
    assert!(brass["pbrMetallicRoughness"].get("baseColorTexture").is_some());
}

#[test]
fn plain_models_and_unbaked_ones_have_no_textures() {
    for source in [
        "part(\"a\", box(1, 1, 1))",
        "part(\"a\", box(1, 1, 1), { material: material(\"steel\") })\nfinish({ bake: false })",
        "part(\"a\", box(1, 1, 1), { material: material(\"glass\") })",
    ] {
        assert!(built(source).finish.is_none(), "{source}");
    }
}

#[test]
fn melted_parts_keep_their_textures() {
    let m = built("const w = material(\"oak\")\nconst a = part(\"a\", box(0.2, 0.2, 0.2), { material: w })\nconst g = part(\"g\", sphere(0.05).on(a), { material: material(\"glass\") })\npart(\"c\", box(0.1, 0.1, 0.1).on(g), { material: w })");
    let f = m.finish.as_ref().unwrap();
    let joined = f.joined(&m, &[vec![1], vec![0, 1, 2]]);
    assert!(joined.uvs[0].is_empty(), "glass alone has no texture");
    let count = |i: usize| m.parts[i].solid.triangles.len();
    assert_eq!(joined.uvs[1].len(), count(0) + count(1) + count(2));
    assert_eq!((joined.uvs[1][0], joined.uvs[1][count(0) + count(1)]), (f.uvs[0][0], f.uvs[2][0]));
}

#[test]
fn a_decal_shows_on_a_part_without_a_material() {
    let m = built(r##"part("board", box(1, 1, 0.1), { decals: [{ sign: "stripe", at: "front", size: 0.5, color: "#ff0000" }] })"##);
    let c = at(&m, 0, [0., 0., -0.05]).0.color;
    assert!(c.x > 3. * c.y, "{c:?}");
}

#[test]
fn colors_do_not_run_into_the_next_chart_in_a_small_image() {
    let colors = ["#ff0000", "#00ff00", "#0000ff"];
    let mut source: String = colors.iter().enumerate().map(|(i, c)| format!("material(\"m{i}\", \"paint\", {{ color: \"{c}\", wear: 0, dirt: 0 }})\n")).collect();
    for i in 0..40 {
        let size = 0.3 + 0.017 * f64::from(i * 7 % 40);
        source += &format!("part(\"p{i}\", box({size}, 0.4, 0.2).move([{i}, 0, 0]), {{ material: \"m{}\" }})\n", i % 3);
    }
    source += "finish({ atlas: 256 })";
    let m = built(&source);
    let f = m.finish.as_ref().unwrap();
    let worst = f.uvs.iter().enumerate().flat_map(|(i, uvs)| uvs.iter().flatten().map(move |&uv| (i, uv))).map(|(i, uv)| {
        // The corners of a face lie at the very rim of its chart.
        let c = f.sample(uv, 1.).color;
        c.element_sum() - c[i % 3]
    });
    let worst = worst.fold(0., f32::max);
    println!("{worst}");
    assert!(worst < 0.1, "{worst}");
}

#[test]
fn a_sign_on_one_of_two_equal_parts_shows_there_and_nowhere_else() {
    let part = |name: &str, x: f64, decals: &str| {
        format!("part(\"{name}\", box(0.25, 0.25, 0.25).move([{x}, 0, 0]), {{ material: \"m\", joint: spin({{ axis: \"y\", at: [{x}, 0, 0] }}), decals: [{decals}] }})\n")
    };
    let sign = "{ sign: \"stripe\", at: \"front\", size: 0.2, color: \"#ff0000\" }";
    for signs in [["", sign], [sign, ""], [sign, sign]] {
        let m = built(&("material(\"m\", \"paint\", { color: \"#101010\", wear: 0, dirt: 0 })\n".to_owned() + &part("a", 1., signs[0]) + &part("b", 2., signs[1])));
        let red = [0, 1].map(|i| at(&m, i, [0., 0., -0.125]).0.color.x > 0.5);
        assert_eq!(red, signs.map(|s| !s.is_empty()));
        let uvs = &m.finish.as_ref().unwrap().uvs;
        assert_eq!(uvs[0] == uvs[1], signs[0] == signs[1], "equal signs share their texels");
    }
}

#[test]
fn new_things_are_even_all_over() {
    // Broad patches of a face, each larger than the grain of a material.
    let spread = |name: &str, used: &str| {
        let m = try_built(&format!("part(\"a\", box(0.8, 0.8, 0.1), {{ material: material(\"m\", \"{name}\", {{ {used} }}) }})"), &Options { limit: Some(512), ..Options::default() }).unwrap();
        let patches: Vec<f32> = (0..64)
            .map(|k| {
                let (x, y) = (-0.35 + 0.1 * (k % 8) as f64, -0.35 + 0.1 * (k / 8) as f64);
                (0..64).map(|i| light(&at(&m, 0, [x + 0.005 * (i % 8) as f64, y + 0.005 * (i / 8) as f64, -0.05]).0)).sum::<f32>() / 64.
            })
            .collect();
        let mean = patches.iter().sum::<f32>() / 64.;
        (patches.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / 64.).sqrt() / mean
    };
    // These are made of rings, layers, scales or pieces that differ.
    let varied = ["wood", "oak", "walnut", "stone", "brick", "rooftile", "rust", "iron", "foliage"];
    let mut bad = vec![];
    for (name, _) in FAMILIES.iter().filter(|f| f.0 != "glass") {
        let (new, old) = (spread(name, "wear: 0, dirt: 0"), spread(name, "wear: 0.7, dirt: 0.5"));
        println!("{name}: new {new:.3} old {old:.3}");
        bad.extend((!varied.contains(name) && new > 0.035).then(|| format!("{name} {new}")));
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn only_covered_surfaces_count_as_unseen() {
    // A shelf 2 mm over a board, and a cup that is open at its top.
    let m = built("part(\"a\", union(box(1, 0.05, 1).on([0, 0, 0]), box(0.9, 0.02, 0.9).on([0, 0.052, 0])), { material: material(\"m\", \"wood\") })
part(\"b\", tube(0.1, 0.01, 0.3).on([2, 0, 0]))");
    let world: Vec<Vec3> = m.world(&BTreeMap::new()).iter().map(|m| m.translation.as_vec3()).collect();
    let sky = Sky::new(&m, &world, &|_| false);
    let buried = |i: usize| sky.buried(i, &m.parts[i].solid, world[i]);
    let (s, hid) = (&m.parts[0].solid, buried(0));
    let faces = |up: bool, height: f64| -> Vec<bool> {
        let of = |t: &usize| s.normal(*t).y * if up { 1. } else { -1. } > 0.9 && s.corners(*t).iter().all(|p| (p.y + f64::from(world[0].y) - height).abs() < 1e-3);
        (0..hid.len()).filter(of).map(|t| hid[t]).collect()
    };
    let (under, top) = (faces(false, 0.052), faces(true, 0.072));
    assert!(!under.is_empty() && under.iter().all(|x| *x), "{under:?}");
    assert!(!top.is_empty() && top.iter().all(|x| !x), "{top:?}");
    assert!(buried(1).iter().all(|x| !x), "the inside of an open tube is seen");
}
