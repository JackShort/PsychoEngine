//! Decals on slants, even wear, rough skins and the way of the grain.
use super::{
    Options,
    tests::{at, built, light, try_built},
};
use crate::kernel::{check, eval, model::Model, recipe, solid::Solid};
use glam::DVec3;

fn codes(source: &str) -> Vec<(String, String)> {
    let doc = recipe::program(source, &serde_json::Map::new()).unwrap_or_else(|f| panic!("{f}")).doc;
    let model = eval::evaluate(&doc, &mut eval::Cache::default()).unwrap().0;
    let all = check::check(&model, &doc).findings;
    all.into_iter().filter(|f| f.code.starts_with("decal")).map(|f| (f.code, f.message)).collect()
}
/// Share of points on the leaning face of [`WEDGE`] that show the decal.
fn shown(m: &Model, half: [f64; 2]) -> f64 {
    let (up, n) = (DVec3::new(-0.6, 0.8, 0.), DVec3::new(0.8, 0.6, 0.));
    let middle = DVec3::new(0.35, 0.2, 0.) + n * 0.;
    let on = |i: i32, k: i32| {
        let p = middle + up * (half[1] * 0.9 * f64::from(i) / 5.) + DVec3::Z * (half[0] * 0.9 * f64::from(k) / 5.);
        at(m, 0, p.to_array()).0.color.x > 0.5
    };
    (-5..=5).flat_map(|i| (-5..=5).map(move |k| (i, k))).filter(|&(i, k)| on(i, k)).count() as f64 / 121.
}
/// A block whose right side leans back by 37 degrees: from (0.5, 0) to
/// (0.2, 0.4).
const WEDGE: &str = "part(\"a\", extrude([[-0.5, 0], [0.5, 0], [0.2, 0.4], [-0.5, 0.4]], 0.6, { axis: \"z\" }), { material: material(\"m\", \"paint\", { color: \"#101418\", wear: 0, dirt: 0 }), decals: [{ sign: \"panel\", color: \"#ffffff\", at: spot(SPOT, \"right\"), size: SIZE }] })";

#[test]
fn a_decal_follows_a_slanted_face() {
    // On the face, off it to either side, and as large as it can be.
    for (spot, size) in [("[0.35, 0.2, 0]", [0.2, 0.1]), ("[0.39, 0.2, 0]", [0.2, 0.1]), ("[0.31, 0.2, 0]", [0.2, 0.1]), ("[0.35, 0.2, 0]", [0.5, 0.4])] {
        let source = WEDGE.replace("SPOT", spot).replace("SIZE", &format!("[{}, {}]", size[0], size[1])).replace("sign: \"panel\"", "sign: \"stripe\"");
        let share = shown(&built(&source), [size[0] / 2., size[1] / 2.]);
        println!("{spot} {size:?} {share}");
        assert!(share > 0.95, "{spot} {size:?}: {share}");
        assert_eq!(codes(&source), []);
    }
}

#[test]
fn a_decal_that_does_not_show_whole_is_named() {
    let with = |spot: &str, size: &str| codes(&WEDGE.replace("SPOT", spot).replace("SIZE", size));
    let large = with("[0.35, 0.2, 0]", "[0.9, 0.2]");
    assert!(large.len() == 1 && large[0].0 == "decal_cropped" && large[0].1.contains("panel") && large[0].1.contains("`a`"), "{large:?}");
    // Nothing of the part is near.
    let lost = with("[0.35, 3, 0]", "[0.1, 0.1]");
    assert!(lost.len() == 1 && lost[0].0 == "decal_misses" && lost[0].1.contains("panel"), "{lost:?}");
}

/// The bare share of a box's front edge and of its front face.
fn bare(wear: f64, bevel: f64) -> [f64; 2] {
    let options = Options { limit: Some(1024), ..Options::default() };
    let source = format!(
        "part(\"a\", box(0.4, 0.4, 0.4).bevel(\"convex\", {bevel}).on([0, 0, 0]), {{ material: material(\"m\", \"paint\", {{ color: \"#c03020\", wear: {wear}, dirt: 0 }}) }})"
    );
    let m = try_built(&source, &options).unwrap();
    let share = |all: Vec<[f64; 3]>| all.iter().map(|&p| f64::from(at(&m, 0, p).0.metal)).sum::<f64>() / all.len() as f64;
    let off = bevel * 0.3;
    let edge = (0..180).map(|i| [-0.18 + 0.002 * f64::from(i), 0.4 - off, -0.2 + off]).collect();
    let face = (0..400).map(|i| [-0.15 + 0.015 * f64::from(i % 20), 0.05 + 0.015 * f64::from(i / 20), -0.2]).collect();
    [share(edge), share(face)]
}

#[test]
fn wear_grows_evenly_and_spares_new_and_open_faces() {
    let steps = [0.03, 0.2, 0.4, 0.6, 0.8, 1.].map(|w| bare(w, 0.003));
    println!("{steps:.3?}");
    assert!(steps[0][0] < 0.03 && steps[0][1] == 0., "new paint is whole");
    assert!(steps[..4].iter().all(|s| s[1] < 0.004), "open faces stay whole until hard use");
    let gains: Vec<f64> = steps.windows(2).map(|w| w[1][0] - w[0][0]).collect();
    assert!(gains[..4].iter().all(|g| *g > 0.12 && *g < 0.35), "{gains:?}");
    // At the end the faces go too.
    assert!(gains[4] >= 0. && steps[5][1] > 0.1);
    // A soft edge lasts longer than a sharp one.
    let soft = bare(0.4, 0.02);
    assert!(soft[0] < steps[2][0] * 0.6, "{soft:?}");
}

#[test]
fn rough_skins_are_in_the_images_alone() {
    let of = |relief: &str| built(&format!("part(\"a\", box(0.1, 0.1, 0.1).on([0, 0, 0]), {{ material: material(\"m\", \"iron\", {{ wear: 0, dirt: 0{relief} }}) }})"));
    let bumps = |m: &Model| {
        let all: Vec<_> = (0..900).map(|i| at(m, 0, [-0.04 + 0.0027 * f64::from(i % 30), 0.01 + 0.0027 * f64::from(i / 30), -0.05]).0).collect();
        let tilt = all.iter().map(|s| f64::from(s.normal.x.hypot(s.normal.y))).sum::<f64>() / 900.;
        (tilt, all.iter().map(|s| f64::from(s.rough)).sum::<f64>() / 900.)
    };
    let plain = of("");
    let (flat, smooth) = bumps(&plain);
    for relief in ["cast", "sand", "hammered"] {
        let m = of(&format!(", relief: \"{relief}\""));
        let (tilt, rough) = bumps(&m);
        println!("{relief} {tilt:.3} {rough:.3}, plain {flat:.3} {smooth:.3}");
        assert_eq!(m.triangles(), plain.triangles());
        assert!(tilt > flat * 1.3 && rough >= smooth, "{relief}");
    }
}

/// The direction in which the front face of a board changes least.
fn runs(source: &str, middle: [f64; 3], reach: f64) -> char {
    let m = built(source);
    let change = |way: DVec3| {
        let side = if way == DVec3::X { DVec3::Y } else { DVec3::X };
        let mut sum = 0.;
        for line in 0..24 {
            let base = DVec3::from(middle) + side * reach * (f64::from(line) / 12. - 1.);
            let list: Vec<f32> = (0..40).map(|i| light(&at(&m, 0, (base + way * reach * (f64::from(i) / 20. - 1.)).to_array()).0)).collect();
            sum += list.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>();
        }
        sum
    };
    if change(DVec3::X) < change(DVec3::Y) { 'x' } else { 'y' }
}

#[test]
fn grain_follows_the_longest_side_or_what_the_recipe_says() {
    let board = |size: &str, paint: &str| format!("const m = material(\"m\", \"oak\", {{ wear: 0, dirt: 0 }})\npart(\"a\", box({size}).on([0, 0, 0]){paint}, {{ material: m }})");
    assert_eq!(runs(&board("0.2, 0.14, 0.05", ""), [0., 0.07, -0.025], 0.05), 'x');
    assert_eq!(runs(&board("0.14, 0.2, 0.05", ""), [0., 0.1, -0.025], 0.05), 'y');
    assert_eq!(runs(&board("0.14, 0.2, 0.05", ".paint(m, { grain: \"x\" })"), [0., 0.1, -0.025], 0.05), 'x');
    // It turns with the board.
    assert_eq!(runs(&board("0.14, 0.2, 0.05", ".paint(m, { grain: \"x\" }).turn([0, 0, 90]).on([0, 0, 0])"), [0., 0.07, -0.025], 0.05), 'y');
}

#[test]
fn rounded_edges_do_not_glue_boards_of_different_grain() {
    let frame = "const m = material(\"m\", \"oak\", { wear: 0, dirt: 0 })
const post = box(0.1, 0.2, 0.05).move([0.15, 0, 0]).mirror(\"x\").paint(m, { grain: \"y\" })
const rail = box(0.4, 0.1, 0.05).move([0, 0.15, 0]).mirror(\"y\").paint(m, { grain: \"x\" })
part(\"a\", union(post, rail).bevel(\"all\", 0.004))";
    let m = built(frame);
    let y = -m.parts[0].origin.y;
    assert_eq!(runs(frame, [0.15, y, -0.025], 0.04), 'y');
    assert_eq!(runs(frame, [0., y + 0.15, -0.025], 0.04), 'x');
}

#[test]
fn a_new_grain_shows_in_a_warm_cache() {
    let doc = |way: &str| recipe::program(&format!("const m = material(\"m\", \"oak\")\npart(\"a\", box(0.2, 0.3, 0.05).paint(m, {{ grain: \"{way}\" }}))"), &serde_json::Map::new()).unwrap().doc;
    let mut cache = super::Cache::default();
    let bake = |way: &str, cache: &mut super::Cache| {
        let doc = doc(way);
        let mut m = eval::evaluate(&doc, &mut eval::Cache::default()).unwrap().0;
        let options = Options { limit: Some(256), ..Options::default() };
        super::finish(&mut m, &doc.finish, &options, cache).unwrap();
        crate::kernel::glb::write(&m).unwrap()
    };
    let (x, y) = (bake("x", &mut cache), bake("y", &mut cache));
    assert!(x != y && y == bake("y", &mut super::Cache::default()) && x == bake("x", &mut cache));
}

#[test]
fn a_chosen_grain_changes_no_shape() {
    let of = |paint: &str| -> Solid { (*built(&format!("const m = material(\"m\", \"oak\")\npart(\"a\", box(0.2, 0.3, 0.05).bevel(\"convex\", 0.004).paint(m{paint}))")).parts[0].solid).clone() };
    let (a, b) = (of(""), of(", { grain: \"x\" }"));
    assert_eq!((a.points, a.triangles), (b.points, b.triangles));
}
