use super::{sample::*, *};
use crate::kernel::{
    SurfaceKind,
    check::Level,
    doc::{JointKind, Material},
    model::{Bone, Clip, Joint, Key, Model, Skeleton, Target, Track},
    organic::skin,
};
use glam::{DAffine3, DQuat, DVec2, DVec3};

/// Write a picture where a person can look at it, when `LOOK` names a folder.
fn look(name: &str, p: &Picture) {
    if let Ok(folder) = std::env::var("LOOK") {
        std::fs::write(format!("{folder}/{name}.png"), p.png().unwrap()).unwrap();
    }
}
fn shot(lens: Lens) -> Shot {
    Shot { lens, ..Shot::default() }
}
fn material(name: &str, color: &str, metal: f64, roughness: f64) -> Material {
    let settings = serde_json::json!({"color": color, "metal": metal, "roughness": roughness});
    Material { name: name.into(), settings: settings.as_object().unwrap().clone(), ..Material::default() }
}
/// A small machine: a bevelled base, a steel post, a brass ball and a lever.
fn machine() -> Model {
    let mut post = cylinder(0.03, 0.16, 48);
    post.transform(DAffine3::from_translation(DVec3::Y * 0.08));
    let mut parts = vec![
        part("base", block(DVec3::new(0.3, 0.06, 0.2), 0.012, 4), DVec3::Y * 0.03),
        part("post", post, DVec3::new(-0.05, 0.03, 0.)),
        part("ball", sphere(0.05, 64), DVec3::new(-0.05, 0.21, 0.)),
        part("lever", block(DVec3::new(0.02, 0.02, 0.16), 0.004, 3), DVec3::new(0.0, 0.07, -0.07)),
        part("rubber", block(DVec3::new(0.06, 0.05, 0.06), 0.02, 6), DVec3::new(0.09, 0.0, 0.03)),
    ];
    for (i, p) in parts.iter_mut().enumerate() {
        p.parent = (i > 0).then_some(0);
        p.material = Some(i as u32);
    }
    parts[4].origin.y = 0.055;
    Model {
        parts,
        materials: vec![
            material("paint", "#7d8a6a", 0., 0.5),
            material("steel", "#b4b6b8", 1., 0.3),
            material("brass", "#d9b45c", 1., 0.25),
            material("white", "#e8e8e6", 0., 0.5),
            material("rubber", "#202024", 0., 0.85),
        ],
        ..Model::default()
    }
}

fn finding(level: Level, at: [f64; 3]) -> Finding {
    Finding {
        level,
        code: "x".into(),
        message: String::new(),
        fix: String::new(),
        parts: vec![],
        at: Some(at),
        pose: BTreeMap::new(),
    }
}
/// The machine with a hinge on its lever.
fn jointed() -> Model {
    let mut m = machine();
    m.parts[3].joint = Some(Joint {
        kind: JointKind::Hinge,
        axis: DVec3::X,
        limits: Some([0., 1.4]),
        pitch: 0.,
        follows: None,
        physics: serde_json::Map::new(),
    });
    m
}

#[test]
fn a_sheet_of_standard_views() {
    let start = std::time::Instant::now();
    let p = views(&machine(), [512, 512], &[]).unwrap();
    println!("sheet {:?}", start.elapsed());
    look("machine", &p);
    assert_eq!((p.width, p.height), (1026, 1026));
}
#[test]
fn gallery() {
    let m = machine();
    let section = Some(([-0.05, 0., 0.], [1., 0., 0.]));
    let marks = [
        finding(Level::Problem, [-0.05, 0.06, -0.03]),
        finding(Level::Warning, [0.0, 0.07, -0.15]),
        finding(Level::Note, [0.0, 0.08, -0.15]),
        finding(Level::Warning, [0.15, 0.0, 0.1]),
    ];
    let shots = [
        Shot { section, ..Shot::default() },
        Shot { section, lens: Lens::Right, ..Shot::default() },
        Shot { wireframe: true, ..Shot::default() },
        Shot { focus: vec!["lever".into()], ..Shot::default() },
    ];
    look("modes", &sheet(&m, &shots, [512, 512], &marks).unwrap());
    look("strip", &strip(&jointed(), "lever", 4, &shot(Lens::Right), [320, 320]).unwrap());
    let parts = named(&m, &shot(Lens::Hero), [512, 512], By::Part).unwrap();
    look("parts", &parts);
    look("surfaces", &named(&m, &shot(Lens::Hero), [512, 512], By::Surface).unwrap());
    let dark = silhouette(&m, &shot(Lens::Hero), [300, 400]).unwrap();
    look("compare", &compare(&dark, &Picture::read(&parts.png().unwrap()).unwrap()));
}
/// About fifty thousand triangles in a dozen parts.
fn large() -> Model {
    let mut parts = vec![part("base", block(DVec3::new(0.5, 0.06, 0.4), 0.012, 12), DVec3::Y * 0.03)];
    for i in 0..12 {
        let at = DVec3::new(f64::from(i % 4) * 0.12 - 0.18, 0.11, f64::from(i / 4) * 0.12 - 0.12);
        parts.push(part(&format!("ball{i}"), sphere(0.05, 64), at));
    }
    Model { parts, ..Model::default() }
}
#[test]
fn a_large_model_is_drawn_quickly() {
    let m = large();
    assert!((45_000..60_000).contains(&m.triangles()), "{}", m.triangles());
    let start = std::time::Instant::now();
    look("large", &views(&m, [512, 512], &[]).unwrap());
    println!("large {:?}", start.elapsed());
}

fn made(op: serde_json::Value, at: [f64; 3]) -> crate::kernel::Solid {
    let mut s = crate::kernel::shapes::build(&serde_json::from_value(op).unwrap()).unwrap();
    s.transform(DAffine3::from_translation(DVec3::from_array(at)));
    s
}
/// A steel valve body with real cuts: a flange with bolt holes, a cross bore
/// through a round barrel, and a handle that hangs over it.
fn valve() -> Model {
    use serde_json::json;
    let barrel = made(json!({"op": "cylinder", "radius": 0.04, "height": 0.2, "axis": "z"}), [0.; 3]);
    let flange = made(json!({"op": "cylinder", "radius": 0.07, "height": 0.015, "axis": "z"}), [0., 0., -0.1]);
    let bore = made(json!({"op": "cylinder", "radius": 0.028, "height": 0.4, "axis": "z"}), [0.; 3]);
    let cross = made(json!({"op": "cylinder", "radius": 0.018, "height": 0.2, "axis": "x"}), [0., 0., 0.03]);
    let mut tools = vec![bore, cross];
    for i in 0..6 {
        let a = f64::from(i) * std::f64::consts::TAU / 6.;
        let at = [0.055 * a.cos(), 0.055 * a.sin(), -0.1];
        tools.push(made(json!({"op": "cylinder", "radius": 0.006, "height": 0.05, "axis": "z"}), at));
    }
    let body = crate::kernel::csg::union(&[&barrel, &flange]).unwrap();
    let body = crate::kernel::csg::cut(&body, &tools.iter().collect::<Vec<_>>(), Some("bore")).unwrap();
    let neck = made(json!({"op": "cylinder", "radius": 0.02, "height": 0.05}), [0., 0.055, 0.03]);
    let wheel = made(json!({"op": "torus", "radius": 0.05, "tube": 0.008}), [0., 0.0, 0.]);
    let spoke = made(json!({"op": "box", "size": [0.1, 0.008, 0.012], "round": 0.002}), [0.; 3]);
    let wheel = crate::kernel::csg::union(&[&wheel, &spoke]).unwrap();
    let foot = made(json!({"op": "box", "size": [0.12, 0.012, 0.1], "round": 0.003}), [0., -0.076, 0.03]);
    let mut parts = vec![
        part("body", body, DVec3::ZERO),
        part("neck", neck, DVec3::ZERO),
        part("wheel", wheel, DVec3::new(0., 0.09, 0.03)),
        part("foot", foot, DVec3::ZERO),
    ];
    for (i, p) in parts.iter_mut().enumerate() {
        p.parent = (i > 0).then_some(0);
        p.material = Some(i as u32);
    }
    Model {
        parts,
        materials: vec![
            Material { name: "gunmetal".into(), ..Material::default() },
            Material { name: "steel".into(), ..Material::default() },
            material("red paint", "#a82a20", 0., 0.35),
            Material { name: "black polymer".into(), ..Material::default() },
        ],
        ..Model::default()
    }
}
#[test]
fn cut_shapes_look_right() {
    let m = valve();
    look("valve", &views(&m, [512, 512], &[]).unwrap());
    let shots = [
        Shot { section: Some(([0.; 3], [1., 0., 0.])), ..Shot::default() },
        Shot { focus: vec!["body".into()], lens: Lens::Orbit { azimuth: 60., elevation: 15. }, ..Shot::default() },
        Shot { wireframe: true, ..Shot::default() },
        Shot { lens: Lens::Bottom, ..Shot::default() },
    ];
    look("valve2", &sheet(&m, &shots, [512, 512], &[]).unwrap());
}

fn at(p: &Picture, x: u32, y: u32) -> [i32; 3] {
    let i = ((y * p.width + x) * 4) as usize;
    [0, 1, 2].map(|k| i32::from(p.rgba[i + k]))
}
fn light(c: [i32; 3]) -> i32 {
    c.iter().sum::<i32>() / 3
}
fn dark(p: &Picture) -> usize {
    p.rgba.chunks(4).filter(|c| c[0] < 128).count()
}
fn count(p: &Picture, is: impl Fn([i32; 3]) -> bool) -> usize {
    p.rgba.chunks(4).filter(|c| is([c[0], c[1], c[2]].map(i32::from))).count()
}
fn magenta(c: [i32; 3]) -> bool {
    c[0] > 120 && c[2] > 90 && c[1] < c[2] / 2 && (c[0] - c[2]).abs() < c[0] / 2
}
fn one(solid: crate::kernel::Solid) -> Model {
    model(vec![part("one", solid, DVec3::ZERO)])
}

#[test]
fn an_outline_has_the_true_proportions_and_fills_the_frame() {
    let m = one(block(DVec3::new(0.3, 0.1, 0.2), 0., 0));
    for (lens, ratio) in [(Lens::Front, 3.), (Lens::Right, 2.), (Lens::Top, 1.5), (Lens::Left, 2.), (Lens::Bottom, 1.5)]
    {
        let p = silhouette(&m, &shot(lens), [400, 400]).unwrap();
        let wide = (0..400).filter(|&x| (0..400).any(|y| light(at(&p, x, y)) < 128)).count() as f64;
        let area = dark(&p) as f64;
        assert!((area / (wide * wide / ratio) - 1.).abs() < 0.015, "{area} for {wide}");
        assert!((355. ..=361.).contains(&wide), "{wide}");
    }
    let round = silhouette(&one(sphere(0.5, 128)), &shot(Lens::Hero), [500, 500]).unwrap();
    let wide = (0..500).filter(|&x| light(at(&round, x, 250)) < 128).count() as f64;
    let mirrored = (0..500 * 500).filter(|i| {
        let (x, y) = (i % 500, i / 500);
        (light(at(&round, x, y)) - light(at(&round, 499 - x, y))).abs() > 100
    });
    let mirrored = mirrored.count();
    assert!(mirrored < 10 && wide > 380., "{mirrored} differ, {wide} wide");
}
#[test]
fn the_nearer_part_covers_the_farther_one() {
    let mut front = part("front", block(DVec3::splat(0.1), 0., 0), DVec3::NEG_Z);
    let mut back = part("back", block(DVec3::splat(0.1), 0., 0), DVec3::Z);
    (front.material, back.material) = (Some(0), Some(1));
    let materials = vec![material("a", "#ff0000", 0., 1.), material("b", "#0000ff", 0., 1.)];
    let m = Model { materials, ..model(vec![front, back]) };
    for (lens, near) in [(Lens::Front, 0), (Lens::Back, 2), (Lens::Orbit { azimuth: 0., elevation: 3. }, 0)] {
        let p = sheet(&m, &[shot(lens)], [200, 200], &[]).unwrap();
        let c = at(&p, 100, 100);
        assert!(c[near] > 100 && c[2 - near] < 60, "{c:?}");
    }
}
#[test]
fn closed_solids_show_no_inner_faces_and_a_turned_one_shows_nothing_else() {
    let shots = [Lens::Hero, Lens::Top, Lens::Bottom, Lens::Orbit { azimuth: 200., elevation: -20. }].map(shot);
    for m in [machine(), valve(), large()] {
        assert_eq!(count(&sheet(&m, &shots, [300, 300], &[]).unwrap(), magenta), 0);
    }
    let mut wrong = block(DVec3::ONE, 0.1, 3);
    wrong.turn();
    assert!(count(&sheet(&one(wrong), &shots[..1], [300, 300], &[]).unwrap(), magenta) > 20_000);
}
#[test]
fn a_cut_shows_walls_a_cavity_and_a_clash() {
    let tube = turned(
        &[[0.3, -0.5], [0.5, -0.5], [0.5, 0.5], [0.3, 0.5], [0.3, -0.5]],
        &[
            ("bottom", SurfaceKind::Flat),
            ("side", SurfaceKind::Curved),
            ("top", SurfaceKind::Flat),
            ("bore", SurfaceKind::Curved),
        ],
        48,
    );
    let mut m = model(vec![part("tube", tube, DVec3::ZERO)]);
    let half = Shot { lens: Lens::Right, section: Some(([0.; 3], [1., 0., 0.])), ..Shot::default() };
    let p = sheet(&m, std::slice::from_ref(&half), [400, 400], &[]).unwrap();
    let orange = |c: [i32; 3]| c[0] > 120 && c[0] > c[2] * 2 && c[1] > c[2];
    let clash = |c: [i32; 3]| c[0] > 90 && c[0] > c[1] * 4 && c[2] > c[1] * 2;
    let cap = count(&p, orange) as f64;
    // Two walls, each a fifth of the width, over the tile's framed square.
    let side = (0..400).filter(|&y| orange(at(&p, 60, y))).count() as f64;
    assert!((cap / (side * side * 0.4) - 1.).abs() < 0.03, "{cap} for {side}");
    assert!(!orange(at(&p, 200, 200)) && count(&p, clash) == 0);
    m.parts.push(part("pin", cylinder(0.35, 0.2, 32), DVec3::ZERO));
    let p = sheet(&m, std::slice::from_ref(&half), [400, 400], &[]).unwrap();
    assert!(orange(at(&p, 200, 200)) && count(&p, clash) > 500);
    // From the kept side the same cut is out of sight.
    let behind = Shot { lens: Lens::Left, ..half };
    assert_eq!(count(&sheet(&m, &[behind], [400, 400], &[]).unwrap(), orange), 0);
}
#[test]
fn the_scale_bar_is_true() {
    let m = one(block(DVec3::ONE, 0., 0));
    let p = sheet(&m, &[shot(Lens::Front)], [512, 512], &[]).unwrap();
    let wide = dark(&silhouette(&m, &shot(Lens::Front), [512, 512]).unwrap()) as f64;
    let metre = wide.sqrt();
    // The white rim along the top of the bar.
    let rim = (0..512).filter(|&x| at(&p, x, 495) == [255; 3]).count() as f64;
    assert!((rim - 2. - metre * 0.2).abs() < 2.5, "{rim} for {metre}");
}
#[test]
fn faint_parts_stay_visible_and_a_pose_moves_only_its_part() {
    let m = jointed();
    let plain = sheet(&m, &[shot(Lens::Right)], [300, 300], &[]).unwrap();
    let mut turned = shot(Lens::Right);
    turned.pose.insert("lever".into(), 1.);
    assert_ne!(sheet(&m, &[turned], [300, 300], &[]).unwrap().rgba, plain.rgba);
    let focus = Shot { focus: vec!["base".into()], lens: Lens::Front, ..Shot::default() };
    let p = sheet(&m, &[focus], [300, 300], &[]).unwrap();
    // The base is green and fills the width. The post above it is pale.
    let base = at(&p, 150, 150);
    assert!(base[1] > base[2] + 15, "{base:?}");
    let post = at(&p, 195, 30);
    let wall = at(&p, 120, 30);
    assert!((light(post) - light(wall)).abs() > 3 && light(post) > 120, "{post:?} on {wall:?}");
}
#[test]
fn light_models_and_dark_models_both_stand_out_and_rest_on_a_shadow() {
    for (color, brighter) in [("#f4f4f2", true), ("#101012", false)] {
        let mut m = one(block(DVec3::ONE, 0.05, 3));
        m.materials = vec![material("m", color, 0., 0.6)];
        m.parts[0].material = Some(0);
        let p = sheet(&m, &[shot(Lens::Front), shot(Lens::Hero)], [300, 300], &[]).unwrap();
        let (own, wall) = (light(at(&p, 150, 150)), light(at(&p, 4, 100)));
        assert!(if brighter { own > wall + 15 } else { own < wall - 60 }, "{own} on {wall}");
        // The floor beside the box is darker than the lit floor on its other side.
        let floor = |x: u32| light(at(&p, 302 + x, 215));
        let nearest = (4..150).map(floor).min().unwrap();
        if brighter {
            assert!(nearest < floor(296) - 40, "{nearest} beside {}", floor(296));
        }
    }
}
#[test]
fn marks_and_labels_appear_where_they_should() {
    let m = machine();
    let shots = [shot(Lens::Front)];
    let plain = sheet(&m, &shots, [512, 512], &[]).unwrap();
    let red = |c: [i32; 3]| c[0] > 190 && c[1] < 50 && c[2] < 60;
    let before = count(&plain, red);
    let ball = finding(Level::Problem, [-0.05, 0.21, -0.05]);
    let p = sheet(&m, &shots, [512, 512], std::slice::from_ref(&ball)).unwrap();
    assert!(count(&p, red) > before + 300);
    // A finding without a place points at its part, and others are left out.
    let named = Finding { at: None, parts: vec!["ball".into()], ..ball.clone() };
    assert!(count(&sheet(&m, &shots, [512, 512], &[named]).unwrap(), red) > before + 300);
    let lost = Finding { at: None, ..ball };
    assert_eq!(sheet(&m, &shots, [512, 512], &[lost]).unwrap().rgba, plain.rgba);
    let labelled = Shot { label: "something else".into(), ..shot(Lens::Front) };
    let other = sheet(&m, &[labelled], [512, 512], &[]).unwrap();
    let row = 512 * 4;
    assert!(other.rgba[..row * 24] != plain.rgba[..row * 24] && other.rgba[row * 24..] == plain.rgba[row * 24..]);
}
#[test]
fn the_thread_count_does_not_change_a_pixel() {
    let shots = [
        shot(Lens::Hero),
        Shot { wireframe: true, focus: vec!["ball".into(), "post".into()], ..Shot::default() },
        Shot { section: Some(([-0.05, 0., 0.], [1., 0., 0.2])), ..Shot::default() },
    ];
    let marks = [finding(Level::Warning, [0., 0.07, -0.15])];
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| sheet(&machine(), &shots, [256, 200], &marks).unwrap().rgba)
    };
    let first = run(1);
    assert!([2, 7].into_iter().all(|n| run(n) == first));
}
/// A model of many pieces has many notes, and the picture must stay free.
#[test]
fn notes_are_not_marked_on_the_picture() {
    let draw = |marks: &[Finding]| sheet(&machine(), &[shot(Lens::Hero)], [256, 200], marks).unwrap().rgba;
    let at = [0., 0.07, -0.15];
    let (bare, noted, warned) = (draw(&[]), draw(&[finding(Level::Note, at)]), draw(&[finding(Level::Warning, at)]));
    assert!(bare == noted && bare != warned);
}
#[test]
fn size_does_not_change_the_picture() {
    let scaled = |k: f64| {
        let mut m = machine();
        for p in &mut m.parts {
            let mut s = (*p.solid).clone();
            s.transform(DAffine3::from_scale(DVec3::splat(k)));
            (p.solid, p.origin) = (std::sync::Arc::new(s), p.origin * k);
        }
        sheet(&m, &[Shot { label: "x".into(), ..Shot::default() }], [256, 256], &[]).unwrap()
    };
    let normal = scaled(1.);
    for k in [0.01, 3000.] {
        let other = scaled(k);
        // Above the scale bar, whose text differs.
        let far = normal.rgba.iter().zip(&other.rgba).take(256 * 4 * 225).filter(|(a, b)| a.abs_diff(**b) > 24).count();
        assert!(far < 400, "{far} at {k}");
    }
}
#[test]
fn names_are_numbered_and_listed() {
    let m = machine();
    let p = named(&m, &shot(Lens::Hero), [400, 400], By::Part).unwrap();
    assert!(p.width > 450 && p.height == 400);
    for i in 0..m.parts.len() {
        let [r, g, b] = super::paint::distinct(i).map(i32::from);
        // At full strength in the list, whatever is seen of the part itself.
        assert!(count(&p, |c| c == [r, g, b]) >= 40, "part {i}");
    }
}
#[test]
fn a_strip_keeps_its_frame_and_explains_missing_joints() {
    let m = jointed();
    let p = strip(&m, "lever", 3, &shot(Lens::Right), [200, 200]).unwrap();
    assert_eq!((p.width, p.height), (604, 200));
    // The base stays exactly where it is while the lever moves.
    let tile = |i: u32| (0..200).map(|x| light(at(&p, i * 202 + x, 165))).collect::<Vec<_>>();
    assert!(tile(0).iter().zip(tile(2)).all(|(a, b)| (a - b).abs() < 40));
    let e = strip(&m, "post", 3, &Shot::default(), [200, 200]).err().unwrap();
    assert!(e.code == "no_joint" && e.message.contains("lever"));
    let slider = Joint { kind: JointKind::Slider, axis: DVec3::X, limits: None, pitch: 0., follows: None, physics: serde_json::Map::new() };
    let mut m = m;
    m.parts[3].joint = Some(slider);
    assert_eq!(strip(&m, "lever", 3, &Shot::default(), [200, 200]).err().unwrap().code, "no_limits");
}
#[test]
fn a_reference_keeps_its_shape_beside_the_picture() {
    let mine = Picture::blank(200, 100, [10, 20, 30]);
    let mut tall = Picture::blank(50, 100, [200, 40, 40]);
    tall.fill([0, 0, 50, 50], [40, 40, 200], 1.);
    let back = Picture::read(&tall.png().unwrap()).unwrap();
    assert_eq!((back.width, back.height, &back.rgba), (50, 100, &tall.rgba));
    let p = compare(&mine, &back);
    assert_eq!((p.width, p.height), (402, 100));
    assert_eq!((at(&p, 100, 50), at(&p, 302, 70), at(&p, 302, 30)), ([10, 20, 30], [200, 40, 40], [40, 40, 200]));
    let bars = (202..402).filter(|&x| at(&p, x, 70) == [128, 132, 137]).count();
    assert_eq!(bars, 150);
    assert_eq!(Picture::read(b"not a png").err().unwrap().code, "png");
}
#[test]
fn bad_requests_say_what_would_work() {
    let m = machine();
    let fail = |s: Shot, tile| sheet(&m, &[s], tile, &[]).err().unwrap();
    let e = fail(Shot { focus: vec!["levr".into()], ..Shot::default() }, [200, 200]);
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("unknown_part", "`lever`"));
    assert_eq!(fail(Shot::default(), [9, 200]).code, "tile_size");
    let gone = Shot { section: Some(([0., -5., 0.], [0., 1., 0.])), ..Shot::default() };
    assert!(fail(gone, [200, 200]).fix.contains("Reverse"));
    assert_eq!(sheet(&Model::default(), &[Shot::default()], [200, 200], &[]).err().unwrap().code, "empty_model");
}
#[test]
fn thin_long_and_lopsided_shapes_are_drawn_whole() {
    for size in [[10., 0.002, 0.002], [1., 0.0001, 1.], [0.002, 3., 0.5]] {
        let mut m = one(block(DVec3::from_array(size), 0., 0));
        m.parts.push(part("group", crate::kernel::Solid::default(), DVec3::Y * 50.));
        for lens in [Lens::Hero, Lens::Front, Lens::Top, Lens::Right] {
            let p = silhouette(&m, &shot(lens.clone()), [256, 256]).unwrap();
            let touches = |x: u32, y: u32| light(at(&p, x, y)) < 250;
            let columns = (0..256).filter(|&x| (0..256).any(|y| touches(x, y))).count();
            let rows = (0..256).filter(|&y| (0..256).any(|x| touches(x, y))).count();
            assert!(columns.max(rows) > 190 && columns < 240 && rows < 240, "{size:?} {lens:?}: {columns} by {rows}");
            sheet(&m, &[shot(lens)], [128, 128], &[]).unwrap();
        }
    }
}
#[test]
fn a_closeup_uses_the_pose_of_its_finding() {
    let m = jointed();
    let pose = BTreeMap::from([("lever".into(), 60.)]);
    let f = Finding { pose, parts: vec!["lever".into(), "gone".into()], ..finding(Level::Problem, [0.; 3]) };
    let s = closeup(&m, &f);
    assert!((s.pose["lever"] - 60f64.to_radians()).abs() < 1e-12);
    assert_eq!(s.focus, ["lever"]);
    sheet(&m, &[s], [200, 200], &[f]).unwrap();
}
/// A post whose upper half hangs on a second bone.
fn boned() -> Model {
    let mut m = one(cylinder(0.03, 1., 24));
    let solid = std::sync::Arc::make_mut(&mut m.parts[0].solid);
    // Enough points along the post to bend.
    *solid = crate::kernel::organic::blend(&[solid], &[], 0.01, None).unwrap();
    let bone =
        |name: &str, parent, y: f64| Bone { name: name.into(), parent, head: DVec3::Y * y, tail: DVec3::Y * (y + 0.5) };
    let bones = vec![bone("lower", None, -0.5), bone("upper", Some(0), 0.)];
    let weights = skin::skin(std::slice::from_ref(&*solid), &bones, &[None; 2]).remove(0).weights;
    m.skeleton = Some(Skeleton { bones, weights: BTreeMap::from([(0, weights)]), ..Skeleton::default() });
    m
}
#[test]
fn bones_bend_in_any_view_strip_and_closeup() {
    let m = boned();
    let turned = |degrees| BTreeMap::from([("upper".to_string(), skin::turn([0., 0., degrees]))]);
    let bent = Shot { bones: turned(90.), ..shot(Lens::Front) };
    let size = |s: &Shot| {
        let p = silhouette(&m, s, [256, 256]).unwrap();
        let dark = |x: u32, y: u32| light(at(&p, x, y)) < 128;
        let wide = (0..256).filter(|&x| (0..256).any(|y| dark(x, y))).count();
        (wide, (0..256).filter(|&y| (0..256).any(|x| dark(x, y))).count())
    };
    let (straight, bow) = (size(&shot(Lens::Front)), size(&bent));
    assert!(straight.0 * 8 < straight.1, "{straight:?}");
    assert!(bow.0.abs_diff(bow.1) < 30, "{bow:?}");
    // A joint and the bones may turn in one shot, and tiles do not mix.
    let both = sheet(&m, &[shot(Lens::Front), bent.clone()], [200, 200], &[]).unwrap();
    look("bones", &both);
    look("bones strip", &strip(&m, "upper", 4, &bent, [200, 200]).unwrap());
    // The name of a bone frames the skin near it, where the pose puts it.
    let near = Shot { focus: vec!["upper".into()], label: "x".into(), ..bent.clone() };
    look("bones near", &sheet(&m, std::slice::from_ref(&near), [256, 256], &[]).unwrap());
    let close = size(&near);
    assert!(close.0 > 120, "{close:?}");
    assert_ne!(close, size(&Shot { focus: vec!["lower".into()], ..near }));

    let fail = |m: &Model, s: Shot| sheet(m, &[s], [200, 200], &[]).err().unwrap();
    let e = fail(&m, Shot { bones: BTreeMap::from([("uper".into(), DQuat::IDENTITY)]), ..Shot::default() });
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("unknown_bone", "`upper`"));
    assert_eq!(fail(&machine(), bent).code, "no_bones");
}
#[test]
fn glass_shows_what_is_behind_it() {
    let pane = |name: &str, opacity: f64| {
        let mut m = model(vec![
            part("ball", sphere(0.2, 32), DVec3::Z * 0.5),
            part("pane", block(DVec3::new(1., 1., 0.02), 0., 0), DVec3::ZERO),
        ]);
        let mut glass = material(name, "#ffffff", 0., 0.5);
        glass.settings.insert("opacity".into(), opacity.into());
        m.materials = vec![material("ball", "#ff0000", 0., 0.8), glass];
        (m.parts[0].material, m.parts[1].material) = (Some(0), Some(1));
        at(&sheet(&m, &[shot(Lens::Front)], [200, 200], &[]).unwrap(), 100, 100)
    };
    let (clear, solid) = (pane("x", 0.2), pane("x", 1.));
    assert!(clear[0] > clear[2] + 40 && (solid[0] - solid[2]).abs() < 25, "{clear:?} {solid:?}");
}
/// A glowing glass bulb in a glass shade, in front of a red ball.
fn bulb(glow: bool, shade: bool) -> Model {
    let mut m = model(vec![
        part("ball", sphere(0.1, 32), DVec3::new(0.12, 0., 0.5)),
        part("bulb", sphere(0.12, 32), DVec3::ZERO),
        part("shade", block(DVec3::splat(0.5), 0., 0), DVec3::ZERO),
    ]);
    let glass = |settings: serde_json::Value| Material {
        name: "x".into(),
        preset: Some("glass".into()),
        settings: settings.as_object().unwrap().clone(),
        ..Material::default()
    };
    let lamp = if glow { serde_json::json!({"glow": "#ffb040", "strength": 2}) } else { serde_json::json!({}) };
    m.materials = vec![material("ball", "#ff0000", 0., 0.8), glass(lamp), glass(serde_json::json!({}))];
    m.parts.iter_mut().zip(0..).for_each(|(p, i)| p.material = Some(i));
    m.parts.truncate(if shade { 3 } else { 2 });
    m
}
#[test]
fn a_glowing_bulb_shows_through_a_glass_shade() {
    let shots = [Lens::Front, Lens::Hero].map(shot);
    let draw = |glow, shade| sheet(&bulb(glow, shade), &shots, [300, 300], &[]).unwrap();
    let (lit, off, bare) = (draw(true, true), draw(false, true), draw(true, false));
    look("bulb", &lit);
    look("bulb-off", &off);
    // The front view is centred on the shade, so the middle is the bulb.
    let (a, b) = (at(&lit, 150, 150), at(&off, 150, 150));
    assert!(a[0] > b[0] + 20 && a[0] > a[2] + 40, "{a:?} lit, {b:?} off");
    let warm = |p: &Picture| count(p, |c| c[0] > 200 && c[0] > c[2] + 40);
    assert!(warm(&lit) > 2000 && warm(&bare) > 2000, "{} and {}", warm(&lit), warm(&bare));
    // The red ball shows through the shade's two sides and through the bulb.
    assert!(count(&off, |c| c[0] > c[1] + 50 && c[0] > c[2] + 50) > 500);
}
#[test]
fn a_cut_face_hides_the_glass_behind_it() {
    let mut m = bulb(true, true);
    m.parts.remove(0);
    let half = Shot { lens: Lens::Right, section: Some(([0.; 3], [1., 0., 0.])), ..Shot::default() };
    let hidden = sheet(&m, std::slice::from_ref(&half), [200, 200], &[]).unwrap();
    m.materials[1] = material("plain", "#3060ff", 0., 0.5);
    assert_eq!(at(&hidden, 60, 60), at(&sheet(&m, &[half], [200, 200], &[]).unwrap(), 60, 60));
}
/// Smears on a flat face look like dirt or bad normals.
#[test]
fn a_flat_face_under_thin_rods_is_shaded_evenly() {
    let rod = |name: &str, x: f64| part(name, block(DVec3::new(0.05, 0.05, 1.2), 0., 0), DVec3::new(x, 0.35, 0.));
    let mut m = model(vec![
        part("slab", block(DVec3::new(1.2, 0.1, 1.2), 0., 0), DVec3::ZERO),
        rod("a", 0.06),
        rod("b", -0.06),
    ]);
    m.materials = vec![material("white", "#f0f0f0", 0., 0.7)];
    m.parts.iter_mut().for_each(|p| p.material = Some(0));
    let p = sheet(&m, &[shot(Lens::Top)], [512, 512], &[]).unwrap();
    look("rods", &p);
    // How far a pixel strays from the straight line between two neighbours,
    // clear of the rods, the slab's edges and what is written on the picture.
    let (mut worst, mut low, mut high) = (0, 255, 0);
    for y in (110..380).step_by(3) {
        for x in (70..190).chain(322..440) {
            let v = |x: u32, y: u32| light(at(&p, x, y));
            let across = 2 * v(x, y) - v(x - 8, y) - v(x + 8, y);
            let down = 2 * v(x, y) - v(x, y - 8) - v(x, y + 8);
            worst = worst.max(across.abs()).max(down.abs());
            (low, high) = (low.min(v(x, y)), high.max(v(x, y)));
        }
    }
    println!("ripple {worst}, shade {low} to {high}");
    assert!(high - low > 8, "the rods should still cast a shadow: {low} to {high}");
    assert!(worst <= 8, "ripple {worst}");
}
/// Front and back faces meet at an outline. Where one falls exactly on a sample
/// the front must win, or a sound part looks turned inside out.
#[test]
fn outlines_never_show_the_back_of_a_sound_part() {
    // The order of the triangles must not matter either.
    let post = cylinder(0.06, 0.5, 16);
    let mut other = post.clone();
    other.triangles.reverse();
    other.owner.reverse();
    for i in 0..150 {
        let x = f64::from(i) * 0.001_37;
        let m = model(vec![
            part("frame", block(DVec3::new(1., 0.1, 0.1), 0., 0), DVec3::ZERO),
            part("post", post.clone(), DVec3::new(x, 0.3, 0.)),
            part("other", other.clone(), DVec3::new(x - 0.3, 0.3, 0.)),
        ]);
        let p = sheet(&m, &[shot(Lens::Front)], [96, 96], &[]).unwrap();
        // Clear of the letters of the axes.
        // Even one sample in eight tints a pixel. The red axis has no blue.
        let tinted = |c: [i32; 3]| c[0] > c[1] + 8 && c[2] > c[1] + 8 && (c[0] - c[2]).abs() < 30;
        assert_eq!(count(&p, tinted), 0, "post at {x}");
    }
}

/// A vent is dark because light hardly reaches its bottom, however fine it is
/// beside the whole model.
#[test]
fn deep_narrow_slots_are_dark() {
    let slab = block(DVec3::new(0.3, 0.2, 0.2), 0., 0);
    let mut slot = block(DVec3::new(0.22, 0.014, 0.08), 0., 0);
    slot.points.iter_mut().for_each(|p| p.z -= 0.1);
    let vented = crate::kernel::csg::cut(&slab, &[&slot], Some("vent")).unwrap();
    let mut worst = 0.;
    for far in [0., 1.] {
        let mut m = model(vec![part("vented", vented.clone(), DVec3::ZERO)]);
        if far > 0. {
            m.parts.push(part("far", block(DVec3::splat(0.2), 0., 0), DVec3::Z * 1.8));
        }
        m.materials = vec![material("white", "#e8e8e8", 0., 0.5)];
        m.parts.iter_mut().for_each(|p| p.material = Some(0));
        for (name, lens) in [("front", Lens::Front), ("side", Lens::Orbit { azimuth: 30., elevation: 20. })] {
            for size in [320, 640] {
                let s = Shot { lens: lens.clone(), focus: vec!["vented".into()], ..Shot::default() };
                let p = sheet(&m, &[s], [size, size], &[]).unwrap();
                look(&format!("slot-{name}-{far}-{size}"), &p);
                let middle = |dy: u32| light(at(&p, size / 2, size / 2 - dy));
                let slot = (0..size / 16).map(|y| middle(y).min(light(at(&p, size / 2, size / 2 + y)))).min().unwrap();
                let face = middle(size / 9);
                println!("SLOT {name} far {far} at {size}: {slot} in {face}");
                worst = f64::max(worst, f64::from(slot) / f64::from(face));
            }
        }
    }
    assert!(worst < 0.5, "{worst}");
}

/// A lamp has no light on it but its own, so it shows the screen alone.
#[test]
fn a_glow_has_the_colour_that_the_player_shows() {
    let screen = world::grading::Grade::default().compile();
    for glow in [0xffb347, 0xff5a2a, 0x40a0ff, 0x8a3a10, 0xffffff] {
        for strength in [1., 4.] {
            let mut m = one(sphere(0.1, 32));
            let mut lamp = material("lamp", "#000000", 0., 1.);
            lamp.settings
                .extend([("glow".into(), format!("#{glow:06x}").into()), ("strength".into(), strength.into())]);
            m.materials = vec![lamp];
            m.parts[0].material = Some(0);
            let c = at(&sheet(&m, &[shot(Lens::Front)], [100, 100], &[]).unwrap(), 50, 50);
            let wanted = screen.apply(super::material::hex(glow) * strength as f32, 1., 0.);
            let wanted = wanted.to_array().map(|x| (world::grading::srgb(x) * 255.).round() as i32);
            println!("GLOW {glow:06x} x{strength}: {c:?} for {wanted:?}");
            // The dome's faint gleam on black comes on top.
            assert!(
                (0..3).all(|k| (-1..=16).contains(&(c[k] - wanted[k]))),
                "{glow:06x} at {strength}: {c:?} for {wanted:?}"
            );
        }
    }
}

/// Mean colours of balls in the player: a new project, seen from the front.
/// The player was measured on 23 December 2026, so this keeps the preview from
/// drifting away.
#[test]
fn colours_come_out_as_in_the_player() {
    for (color, wanted) in [
        ("#e66f18", [203, 116, 35]),
        ("#b3382c", [176, 58, 47]),
        ("#c01010", [184, 31, 35]),
        ("#4c7a45", [81, 126, 66]),
        ("#355f9c", [57, 98, 148]),
        ("#5a3218", [97, 53, 38]),
        ("#808080", [136, 132, 124]),
        ("#303030", [52, 52, 51]),
    ] {
        let mut m = one(sphere(0.1, 48));
        m.materials = vec![material("ball", color, 0., 0.6)];
        m.parts[0].material = Some(0);
        let picture = sheet(&m, &[shot(Lens::Front)], [200, 200], &[]).unwrap();
        look("ball", &picture);
        let (mut sum, mut count) = ([0; 3], 0);
        for (x, y) in (0..200)
            .flat_map(|x| (0..200).map(move |y| (x, y)))
            .filter(|(x, y)| (x - 100i32).pow(2) + (y - 100i32).pow(2) < 64 * 64)
        {
            let c = at(&picture, x as u32, y as u32);
            sum = std::array::from_fn(|k| sum[k] + c[k]);
            count += 1;
        }
        let mean = sum.map(|x| f64::from(x / count));
        println!("BALL {color}: {mean:?} for {wanted:?}");
        assert!((0..3).all(|k| (mean[k] - f64::from(wanted[k])).abs() < 8.), "{color}: {mean:?} for {wanted:?}");
    }
}

#[test]
fn plain_glass_is_as_clear_in_a_preview_as_in_the_file() {
    let glass = Material { name: "pane".into(), preset: Some("glass".into()), ..Material::default() };
    let shown = super::material::Look::of(&glass).opacity;
    let mut m = one(block(DVec3::ONE, 0., 0));
    m.materials = vec![glass];
    m.parts[0].material = Some(0);
    let bytes = crate::kernel::glb::write(&m).unwrap();
    let file = gltf::Glb::from_slice(&bytes).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&file.json).unwrap();
    let through = json["materials"][0]["extensions"]["KHR_materials_transmission"]["transmissionFactor"].as_f64();
    assert!((through.unwrap() - f64::from(1. - shown)).abs() < 1e-6, "{through:?} beside {shown}");
}
#[test]
fn a_closeup_shows_a_small_place_wherever_the_pose_has_put_it() {
    // A stud of 2 cm on the left of a block of 1 m, on a hinge about Y.
    let mut m = model(vec![
        part("block", crate::kernel::check::fixtures::block([1.; 3], [0.; 3]), DVec3::ZERO),
        part("stud", crate::kernel::check::fixtures::block([0.02; 3], [0.; 3]), DVec3::new(-0.51, 0.2, 0.1)),
    ]);
    m.materials = vec![material("grey", "#888888", 0., 0.8), material("pink", "#ff00c8", 0., 0.8)];
    m.parts[0].material = Some(0);
    m.parts[1].material = Some(1);
    m.parts[1].parent = Some(0);
    m.parts[0].joint =
        Some(Joint { kind: JointKind::Hinge, axis: DVec3::Y, limits: None, pitch: 0., follows: None, physics: serde_json::Map::new() });
    m.parts[1].sockets = vec![crate::kernel::model::Socket {
        name: "tip".into(),
        frame: glam::DAffine3::from_mat3_translation(crate::kernel::solid::basis(-DVec3::X), DVec3::X * -0.01),
        accepts: vec![],
    }];
    let share = |lens: Lens, at: At, size: Option<f64>, turn: f64| {
        let shot = Shot {
            lens,
            close: Some(Close { at, size }),
            pose: BTreeMap::from([("block".into(), turn)]),
            ..Shot::default()
        };
        let p = sheet(&m, &[shot], [200, 200], &[]).unwrap();
        look("closeup", &p);
        count(&p, magenta) as f64 / f64::from(p.width * p.height)
    };
    let named = |n: &str| At::Named(n.into());
    let quarter = std::f64::consts::FRAC_PI_2;
    let straight = share(Lens::Left, At::Point([-0.52, 0.2, 0.1]), Some(0.04), 0.);
    // It is 0.02 wide in a picture of exactly 0.04.
    assert!((straight - 0.25).abs() < 0.01, "{straight}");
    // A quarter turn brings the left side to the back or the front.
    let turned = [Lens::Front, Lens::Back].map(|l| share(l, named("tip"), Some(0.04), quarter));
    assert!(turned.iter().any(|t| (t - straight).abs() < 0.02), "{turned:?}");
    // The usual view turns to the side that the place faces.
    for place in ["tip", "stud.left", "stud"] {
        let size = (place == "tip").then_some(0.04);
        assert!(share(Lens::Hero, named(place), size, 0.) > 0.08, "{place}");
    }
    // A clip moves the place too. Halfway it has turned a quarter.
    let key = |time, turn| Key {
        time,
        translation: DVec3::ZERO,
        rotation: glam::DQuat::from_rotation_y(turn),
        scale: DVec3::ONE,
    };
    let mut spun = m.clone();
    spun.clips = vec![Clip {
        name: "spin".into(),
        seconds: 2.,
        looping: false,
        tracks: vec![Track { target: Target::Part(0), keys: vec![key(0., 0.), key(2., quarter * 2.)] }],
    }];
    let shares = [Lens::Front, Lens::Back].map(|lens| {
        let shot = Shot {
            lens,
            close: Some(Close { at: named("tip"), size: Some(0.04) }),
            clip: Some(("spin".into(), 1.)),
            ..Shot::default()
        };
        let p = sheet(&spun, &[shot], [200, 200], &[]).unwrap();
        count(&p, magenta) as f64 / f64::from(p.width * p.height)
    });
    assert!(shares.iter().any(|t| (t - straight).abs() < 0.02), "{shares:?}");
    let wrong = |at: At, size| {
        sheet(&m, &[Shot { close: Some(Close { at, size }), ..Shot::default() }], [200, 200], &[])
            .map(|_| ())
            .unwrap_err()
    };
    assert_eq!(
        (wrong(named("tap"), None).code.as_str(), wrong(named("tap"), None).fix.as_str()),
        ("unknown_place", "`tip`")
    );
    assert_eq!(wrong(named("tip"), Some(0.)).code, "closeup_size");
}

/// What the engine's renderer gets, looked at through its own kind of camera:
/// upright, aimed at a target, rolled about the line of sight.
#[test]
fn a_plan_for_the_engine_frames_the_same_things() {
    let m = jointed();
    let turn = |angle: f64| BTreeMap::from([(m.parts.iter().find(|p| p.joint.is_some()).unwrap().name.clone(), angle)]);
    let shots = [
        shot(Lens::Hero),
        shot(Lens::Top),
        shot(Lens::Bottom),
        shot(Lens::Left),
        Shot { pose: turn(1.), ..shot(Lens::Hero) },
        Shot { pose: turn(1.), close: Some(Close { at: At::Point([0., 0.1, 0.]), size: Some(0.05) }), ..shot(Lens::Front) },
    ];
    let p = plan(&m, &shots, [400, 300]).unwrap();
    assert_eq!(p.eyes.iter().map(|e| e.stand).collect::<Vec<_>>(), [0, 0, 0, 0, 1, 1]);
    assert_eq!(p.eyes.iter().map(Eye::under).collect::<Vec<_>>(), [false, false, true, false, false, false]);
    assert!(p.stands.iter().all(Stand::rigid) && p.stands[0].bounds.max != p.stands[1].bounds.max);
    for (i, e) in p.eyes.iter().enumerate().take(5) {
        let still = p.stands[e.stand].still(&m);
        let (dir, tall) = ((e.target - e.eye).normalize(), (e.fov.to_radians() * 0.5).tan());
        let up = if dir.y.abs() > 0.99995 { DVec3::NEG_Z } else { DVec3::Y };
        let side = DQuat::from_axis_angle(dir, e.roll) * dir.cross(up).normalize();
        let up = side.cross(dir);
        let (mut low, mut high) = (glam::DVec2::MAX, glam::DVec2::MIN);
        for q in still.parts.iter().flat_map(|p| p.solid.points.iter()) {
            let d = *q - e.eye;
            let at = glam::dvec2(d.dot(side) * 3. / 4., d.dot(up)) / (d.dot(dir) * tall);
            (low, high) = (low.min(at), high.max(at));
        }
        // Whole, and as large as the frame allows on one of its sides.
        assert!(low.min_element() > -1. && high.max_element() < 1., "{i}: {low} {high}");
        assert!((high - low).max_element() > 1.5, "{i}: {low} {high}");
    }
    let mut wire = shot(Lens::Front);
    wire.wireframe = true;
    assert_eq!(plan(&m, &[wire], [400, 300]).err().unwrap().code, "quick_only");
}
#[test]
fn a_bent_bone_gives_the_engine_a_shape_of_its_own() {
    let m = boned();
    let upper = BTreeMap::from([("upper".into(), DQuat::from_rotation_z(1.5))]);
    let shots = [shot(Lens::Front), Shot { bones: upper, ..shot(Lens::Front) }];
    let p = plan(&m, &shots, [200, 200]).unwrap();
    assert_eq!(p.stands.iter().map(Stand::rigid).collect::<Vec<_>>(), [true, false]);
    let wide = |k: usize| p.stands[k].still(&m).bounds().unwrap().size().x;
    assert!(wide(0) < 0.1 && wide(1) > 0.4, "{} {}", wide(0), wide(1));
    assert!(p.stands[1].still(&m).skeleton.is_none());
}

/// The first three numbers as they are, without the engine's colours.
fn plain(_: &str, values: &[[f32; 4]], _: u32) -> Vec<u8> {
    values.iter().flat_map(|v| v.map(|x| (x.clamp(0., 1.) * 255.) as u8)).collect()
}

#[test]
fn passes_show_turned_faces_cuts_and_no_neighbours() {
    let passes = |m: &Model, s: Shot, list: &[&str]| {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        super::passes(m, &[s], [200; 2], &[], &list, &plain).unwrap()
    };
    let block = |turned: bool| {
        let mut s = block(DVec3::splat(0.2), 0., 1);
        if turned {
            s.triangles.iter_mut().for_each(|t| t.swap(1, 2));
        }
        one(s)
    };
    let front = |m: &Model| passes(m, shot(Lens::Front), &["backfaces"]);
    assert_eq!(at(&front(&block(false)), 100, 100), [255; 3]);
    assert_eq!(at(&front(&block(true)), 100, 100), [0; 3]);
    // The middle of a cut block is cut material in every pass.
    let cut = Shot { section: Some(([0., 0., 0.], [0., 0., -1.])), ..shot(Lens::Front) };
    let p = passes(&block(false), cut, &["geomNormals", "position"]);
    look("passes-cut", &p);
    assert!([[100, 100], [302, 100]].iter().all(|&[x, y]| at(&p, x, y)[0] > 100 && at(&p, x, y)[0] > at(&p, x, y)[2] + 40), "{:?}", at(&p, 100, 100));
    // Only what is in focus, as the renderer has it. The picture itself comes along.
    let m = machine();
    let p = passes(&m, Shot { focus: vec!["ball".into()], ..shot(Lens::Front) }, &["beauty", "backfaces"]);
    look("passes-focus", &p);
    let shown = (0..200).flat_map(|y| (202..402).map(move |x| (x, y))).filter(|&(x, y)| at(&p, x, y) == [255; 3]).count();
    let ball = (0..200).filter(|&x| at(&p, 202 + x, 100) == [255; 3]).count() as f64;
    assert!((shown as f64 / (ball * ball * 0.785) - 1.).abs() < 0.08, "{shown} {ball}");
}

/// A view through a known camera shows every place where that camera has it,
/// in the quick picture and in what the other renderers are told.
#[test]
fn a_known_camera_puts_everything_where_it_sees_it() {
    use crate::kernel::photo::Camera;
    let size = [300, 200];
    let spots = [DVec3::new(-0.4, 0.1, -0.3), DVec3::new(0.5, 0.9, 0.2), DVec3::new(0.1, 0.3, 0.6)];
    for camera in [
        Camera { eye: DVec3::new(0.8, 1.4, -2.5), target: DVec3::new(0.1, 0.4, 0.), fov: 45., roll: 20. },
        // From within what the usual views keep away from, and from below.
        Camera { eye: DVec3::new(-1.5, -0.4, -1.), target: DVec3::new(0., 0.5, 0.1), fov: 70., roll: -8. },
    ] {
        let plain = |_| material("pink", "#ff00c8", 0., 0.8);
        for (i, at) in spots.into_iter().enumerate() {
            // The others are there and widen what a usual view would show.
            let mut m = model(spots.iter().enumerate().map(|(k, p)| part(["a", "b", "c"][k], crate::kernel::check::fixtures::block([0.05; 3], [0.; 3]), *p)).collect());
            m.materials = vec![plain(0), material("grey", "#888888", 0., 0.8)];
            (0..3).for_each(|k| m.parts[k].material = Some(u32::from(k != i)));
            let shot = Shot { lens: Lens::Camera(camera), ..Shot::default() };
            let p = sheet(&m, std::slice::from_ref(&shot), size, &[]).unwrap();
            look("known-camera", &p);
            let hits: Vec<DVec2> = p.rgba.chunks_exact(4).enumerate().filter(|(_, c)| magenta([c[0], c[1], c[2]].map(i32::from))).map(|(k, _)| DVec2::new((k % 300) as f64 + 0.5, (k / 300) as f64 + 0.5)).collect();
            let middle = hits.iter().sum::<DVec2>() / hits.len() as f64;
            let want = camera.see(at, DVec2::new(300., 200.)).unwrap().0;
            assert!(!hits.is_empty() && middle.distance(want) < 1., "{at} is at {middle}, not {want}");
            let plan = plan(&m, &[shot], size).unwrap();
            let eye = &plan.eyes[0];
            let back = Camera { eye: eye.eye, target: eye.target, fov: eye.fov, roll: eye.roll.to_degrees() };
            assert!(back.see(at, DVec2::new(300., 200.)).unwrap().0.distance(want) < 1e-6, "{back:?}");
            assert_eq!(eye.under(), camera.eye.y < 0.);
        }
    }
}
