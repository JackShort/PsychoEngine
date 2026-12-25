//! The sizes that the guide states, measured on the patterns themselves.
use super::{
    Options,
    form::Piece,
    motif::{BRICK, JOINT, Motif, TILE, sizes},
    surface::{FAMILIES, Family, Film, Recipe, Relief, Site},
};
use crate::kernel::doc::Material;
use glam::{Mat3, Vec3};
use serde_json::{Map, Value, json};

fn recipe(preset: &str, settings: Value) -> Recipe {
    let mut settings = settings.as_object().unwrap().clone();
    settings.extend([("wear".into(), json!(0)), ("dirt".into(), json!(0))]);
    Recipe::new(Some(&Material { name: "m".into(), preset: Some(preset.into()), settings, ..Material::default() }), &Map::new())
}
/// Many texels to one of the pattern, on the front of a board 12 cm high.
fn seen(r: &Recipe, q: Vec3, texel: f32) -> Film {
    let piece = Piece { turn: Mat3::IDENTITY, center: Vec3::ZERO, size: Vec3::new(1., 0.12, 0.03), round: false, seed: 5, told: false };
    r.bare(&Site { p: q.into(), q: q.into(), n: Vec3::Z, m: Vec3::Z, piece: &piece, texel, near: &[], round: 0., rub: 0., edge: 0., crease: 0., reach: 0.01, sky: 1., ground: f32::INFINITY })
}
/// How much two places differ that lie `step` apart, on average: in height
/// where the pattern has any, else in colour or gloss.
fn differ(r: &Recipe, way: Vec3, size: f32, step: f32) -> f32 {
    let value = |f: Film| [f.height * 1e4, f.color.element_sum(), f.rough];
    let mut sum = [0f32; 3];
    for line in 0..24u32 {
        let start = Vec3::new(0.011 + line as f32 * 0.0731, 0.004 + line as f32 * 0.0517, 0.);
        let start = if way.y > 0. { start } else { Vec3::new(start.x, 0.0375 + (line % 3) as f32 * 0.075, 0.) };
        for k in 0..120 {
            let at = start + way * size * k as f32 * 0.0531;
            let (a, b) = (value(seen(r, at, size / 60.)), value(seen(r, at + way * size * step, size / 60.)));
            (0..3).for_each(|c| sum[c] += (a[c] - b[c]).powi(2));
        }
    }
    if sum[0] > 0. { sum[0] } else { sum[1] + sum[2] }
}

/// Bricks, tiles, tows and threads come again after a fixed distance.
#[test]
fn regular_patterns_come_again_where_the_guide_says() {
    let size = |f: Family| f.motif().unwrap().size;
    for (name, way, after, off) in [
        ("brick", Vec3::X, size(Family::Brick), 0.1),
        ("brick", Vec3::Y, BRICK[1] + JOINT, 0.1),
        ("rooftile", Vec3::X, size(Family::Rooftile), 0.1),
        ("rooftile", Vec3::Y, TILE[1], 0.1),
        ("carbon", Vec3::X, size(Family::Carbon) * 4., 0.1),
        // Over one and under the next. Its threads wander a little.
        ("fabric", Vec3::X, size(Family::Fabric) * 2., 0.25),
    ] {
        let r = recipe(name, json!({}));
        let d = [1. - off, 1., 1. + off].map(|k| differ(&r, way, after, k));
        println!("{name} {way}: {d:?}");
        assert!(d[1] < 0.75 * d[0] && d[1] < 0.75 * d[2], "{name} does not repeat after {after} m: {d:?}");
    }
}

/// The others have no fixed distance. Places much nearer than one pattern look
/// alike, and half of one apart they differ about as much as they ever do.
#[test]
fn loose_patterns_are_as_large_as_the_guide_says() {
    let mut all: Vec<(String, Recipe, Motif)> = FAMILIES
        .iter()
        .filter(|(n, _)| !["brick", "rooftile", "carbon", "fabric"].contains(n))
        .filter_map(|&(n, f)| Some((n.into(), recipe(n, json!({})), f.motif()?)))
        .collect();
    for (n, k) in [("cast", Relief::Cast), ("sand", Relief::Sand), ("hammered", Relief::Hammered)] {
        let m = Material { name: "m".into(), settings: json!({"relief":n}).as_object().unwrap().clone(), ..Material::default() };
        all.push((n.into(), Recipe::new(Some(&m), &Map::new()), k.motif()));
    }
    let mut bad = vec![];
    for (name, r, m) in all {
        let d = [0.04, 0.5, 1.5].map(|k| differ(&r, Vec3::Y, m.size, k));
        let (near, half) = (d[0] / d[1], d[1] / d[2]);
        println!("{name}: {near:.2} {half:.2}");
        // These lie on swells that are higher and far wider.
        let least = if ["gunmetal", "titanium", "plaster"].contains(&name.as_str()) { 0.15 } else { 0.4 };
        if !(near < 0.4 && half > least) {
            bad.push(format!("{name}: {near:.2} {half:.2}"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn the_guide_lists_every_pattern() {
    let text = sizes();
    println!("{text}");
    for (name, f) in FAMILIES {
        assert_eq!(text.contains(&format!("{name}: ")) || text.contains(&format!("{name}, ")), f.motif().is_some(), "{name}");
    }
}

/// A build says when the texture has no room for a pattern, and only then.
#[test]
fn a_pattern_too_fine_for_the_texture_is_reported() {
    let advice = |size: f64, material: &str| {
        // Wide flat faces would repeat a sharper image of their own.
        let shape = if size > 2. { format!("sphere({})", size / 2.) } else { format!("box({size}, {size}, {size})") };
        let source = format!("part(\"a\", {shape}.on([0, 0, 0]), {{ material: material(\"cloth\", {material}) }})");
        let doc = crate::kernel::recipe::run(&source, &Map::new()).unwrap();
        let mut model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
        super::finish(&mut model, &doc.finish, &Options { limit: Some(512), ..Options::default() }, &mut super::Cache::default()).unwrap();
        let out = model.finish.as_ref().unwrap().advice().unwrap_or_default();
        println!("{size} {material}: {out}");
        out
    };
    let a = advice(1., "\"fabric\"");
    assert!(a.contains("The threads of `cloth` are 2.1 mm") && a.contains("3.0 times as large") && !a.contains("hardly"), "{a}");
    let a = advice(3., "\"fabric\"");
    assert!(a.contains("still hardly show"), "{a}");
    // What it proposes is enough.
    let scale: f64 = a.split("`scale: ").nth(1).unwrap().split('`').next().unwrap().parse().unwrap();
    assert!(!advice(3., &format!("\"fabric\", {{ scale: {scale} }}")).contains("cloth"));
    assert_eq!(advice(0.1, "\"fabric\""), "");
    // Brush marks are lost on most things, and nobody misses them, unless
    // somebody asked for them.
    assert_eq!(advice(1., "\"steel\""), "");
    assert!(advice(1., "\"steel\", { scale: 1.5 }").contains("The brush marks of `cloth` are 1 mm"));
    // The bands of the rings make it wood where single rings are gone.
    assert_eq!(advice(1.5, "\"wood\""), "");
    let a = advice(1., "\"iron\", { relief: \"sand\" }");
    assert!(a.contains("The sand grains of `cloth` are 1.8 mm"), "{a}");
    assert_eq!(advice(0.1, "\"iron\", { relief: \"hammered\" }"), "");
}
