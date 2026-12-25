//! Soft forms, relief and rigs as a recipe writes them.
use super::*;
use crate::kernel::{check, eval, organic::skin};

fn run(source: &str) -> Run {
    program(source, &Map::new()).unwrap_or_else(|f| panic!("{source}\n{f:?}"))
}
fn built(shape: &str) -> crate::kernel::Solid {
    let doc = run(&format!("part(\"p\", {shape})")).doc;
    let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap_or_else(|f| panic!("{shape}\n{f:?}"));
    let s = (*model.parts[0].solid).clone();
    assert!(s.closure().is_closed(), "{shape}");
    s
}

#[test]
fn an_ellipsoid_has_its_sizes() {
    let s = built("ellipsoid(0.3, 0.5, 0.2)");
    let size = s.bounds().unwrap().size();
    assert!((size - glam::DVec3::new(0.3, 0.5, 0.2)).abs().max_element() < 0.003, "{size}");
}
#[test]
fn a_limb_runs_through_its_points_at_their_thickness() {
    let s = built("limb([[0, 0, 0], [0, -0.3, 0], [0, -0.6, 0]], [0.06, 0.05, 0.03])");
    let b = s.bounds().unwrap();
    assert!((b.max.y - 0.06).abs() < 1e-3 && (b.min.y + 0.63).abs() < 1e-3, "{b:?}");
    let wide = |y: f64| s.points.iter().filter(|p| (p.y - y).abs() < 0.03).map(|p| p.x.hypot(p.z)).fold(0., f64::max);
    assert!((wide(-0.3) - 0.05).abs() < 0.003, "{}", wide(-0.3));
    // Never thicker than its keys on the way.
    assert!(s.points.iter().all(|p| p.x.hypot(p.z) < 0.0601));
    // A tighter bend than a tube can make becomes a joint.
    for bend in ["[[0, 0.5, 0], [0, 0.37, -0.04], [0, 0.23, 0.06], [0, 0.06, 0.02]], [0.085, 0.062, 0.031, 0.024]", "[[0, 0, 0], [0.1, 0, 0], [0.1, 0.1, 0], [0, 0.1, 0]], 0.045", "[[0, 0, 0], [0.2, 0, 0], [0.02, 0.05, 0]], 0.03"] {
        assert_eq!(built(&format!("limb({bend})")).shells().len(), 1, "{bend}");
    }
    let flat = built("limb([[0, 0, 0], [0.4, 0, 0]], 0.05, { flat: 0.5 })").bounds().unwrap().size();
    assert!((flat.y.min(flat.z) - 0.05).abs() < 1e-3 && (flat.y.max(flat.z) - 0.1).abs() < 1e-3, "{flat}");
}
#[test]
fn rocks_fit_their_size_and_differ_by_seed() {
    let rock = |seed: u32| built(&format!("rock(1.2, 0.8, 1, {{ seed: {seed} }})"));
    let (a, b) = (rock(1), rock(2));
    assert!(a.points != b.points && a == rock(1));
    for s in [&a, &b] {
        let size = s.bounds().unwrap().size();
        assert!(s.triangles.len() <= 3000 && s.shells().len() == 1);
        assert!(size.cmplt(glam::DVec3::new(1.3, 0.9, 1.1)).all() && size.cmpgt(glam::DVec3::new(0.8, 0.5, 0.65)).all(), "{size}");
        assert!(s.volume() > 0.35 * 0.96 && s.surfaces.iter().all(|x| x.answers("rock")));
    }
}
#[test]
fn relief_and_budgets_chain() {
    let s = built("ellipsoid(0.4, 0.4, 0.4).displace(0.01, 0.08, { relief: \"ridged\", stretch: [1, 4, 1], detail: 2, seed: 3 }).reduce(900)");
    assert!((800..=900).contains(&s.triangles.len()), "{}", s.triangles.len());
    let limb = "limb([[0, 0, 0], [0, 0.5, 0], [0.3, 0.8, 0]], 0.06)";
    let bark = built(&format!("{limb}.displace(0.006, 0.05, {{ relief: \"plates\", stretch: 5, detail: 2 }})"));
    let rough = built(&format!("{limb}.displace(0.006, 0.05, {{ relief: \"plates\", detail: 2 }})"));
    assert!(bark.closure().is_closed() && bark != rough);
}
#[test]
fn a_draft_keeps_the_form_and_leaves_the_final_alone() {
    let source = "part(\"a\", ellipsoid(0.4, 0.4, 0.4).displace(0.01, 0.08, { detail: 3 }))";
    let doc = crate::kernel::recipe::program(source, &serde_json::Map::new()).unwrap().doc;
    let mut cache = crate::kernel::eval::Cache::default();
    let mut made = |doc: &crate::kernel::doc::Doc| crate::kernel::eval::evaluate(doc, &mut cache).unwrap().0;
    let full = made(&doc);
    let mut quick = doc.clone();
    quick.draft();
    let draft = made(&quick);
    assert!(draft.triangles() * 8 < full.triangles(), "{} {}", draft.triangles(), full.triangles());
    let size = |m: &crate::kernel::model::Model| m.bounds().unwrap().size();
    assert!(size(&draft).distance(size(&full)) < 0.03);
    // The cache keeps them apart.
    assert_eq!(made(&doc).parts[0].digest, full.parts[0].digest);
}
#[test]
fn soft_faults_teach() {
    let mut wrong = vec![];
    for (source, code, says, fix) in [
        ("limb([[0, 0, 0], [0, 1, 0], [0, 2, 0]], [0.1, 0.2])", "out_of_range", "3 points but 2 radii", "[0.1, 0.2, 0.2]"),
        ("limb([[0, 0, 0], [0, 0, 0]], 0.1)", "out_of_range", "points[1]", "limb("),
        ("limb([[0, 0, 0]], 0.1)", "wrong_type", "2 points", "limb("),
        ("box(1, 1, 1).subdivide(2, { hold: 1 })", "missing_argument", "needs keep", "keep: \"all\", hold: 1"),
        ("box(1, 1, 1).displace(0.3, 0.1)", "out_of_range", "0.1 between bumps", "shape.displace(0.03"),
        ("box(1, 1, 1).displace(0.01, 0.1, { relief: \"ridges\" })", "unknown_value", "ridges", "ridged"),
        ("box(1, 1, 1).displace(0.01, 0.1, { octaves: 3 })", "unknown_option", "octaves", "detail"),
        ("box(1, 1, 1).simplify(100)", "unknown_method", "simplify", "reduce"),
        ("boulder(1, 1, 1)", "unknown_name", "boulder", "rock"),
        ("box(1, 1, 1).reduce(3)", "out_of_range", "20", "reduce("),
    ] {
        let f = program(&format!("const a = 1\nconst s = {source}\npart(\"p\", s)"), &Map::new()).expect_err(source);
        println!("{source}\n  {}: {} Try: {}", f.code, f.message, f.fix);
        assert_eq!(f.line, Some(2), "{source}");
        assert!(f.message.contains(says) || f.fix.contains(says), "{source}: {f:?}");
        assert!(f.fix.contains(fix), "{source}: {f:?}");
        if f.code != code { wrong.push((source, code, f.code.to_string())); }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

const FIGURE: &str = r#"
const body = blend([ellipsoid(0.24, 0.24, 0.24), limb([[-0.45, 0, 0], [0.45, 0, 0]], 0.035)], 0.03)
part("body", body.at([0, 0.12, 0]))
rig([
  { name: "spine", head: [0, 0.04, 0], tail: [0, 0.2, 0] },
  { name: "arm", parent: "spine", head: [0.1, 0.12, 0], tail: [0.27, 0.12, 0], mirror: true },
  { name: "hand", parent: "arm", tail: [0.45, 0.12, 0] },
  EXTRA
])
clip("wave", { seconds: 1, tracks: { hand_left: [{ time: 0, rotate: [0, 0, 0] }, { time: 1, rotate: [0, 0, -60] }] } })
"#;
#[test]
fn mirrored_bones_come_in_pairs_and_move_the_skin() {
    let doc = run(&FIGURE.replace("EXTRA", "")).doc;
    let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap();
    let s = model.skeleton.as_ref().unwrap();
    let list: Vec<(&str, Option<usize>, f64)> = s.bones.iter().map(|b| (b.name.as_str(), b.parent, b.tail.x)).collect();
    assert_eq!(list, [("spine", None, 0.), ("arm_right", Some(0), 0.27), ("arm_left", Some(0), -0.27), ("hand_right", Some(1), 0.45), ("hand_left", Some(2), -0.45)]);
    assert!(check::check(&model, &doc).findings.is_empty(), "{:?}", check::check(&model, &doc).findings);
    let bent = skin::pose(&model, &[("hand_left".to_string(), glam::DQuat::from_rotation_z(-1.))].into());
    let top = |m: &crate::kernel::model::Model| m.parts[0].solid.points.iter().zip(&model.parts[0].solid.points).filter(|(_, p)| p.x < -0.4).map(|(q, p)| q.distance(*p)).fold(0., f64::max);
    assert!(top(&bent) > 0.1);
}
#[test]
fn bones_that_do_nothing_and_bare_skin_are_named() {
    let found = |extra: &str, skin: &str| {
        let doc = run(&FIGURE.replace("EXTRA", extra).replace("ellipsoid(", skin)).doc;
        let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap();
        check::check(&model, &doc).findings
    };
    let f = found("{ name: \"wing\", parent: \"spine\", head: [0, 0.9, 0.5], tail: [0, 1.2, 0.8] },", "ellipsoid(");
    assert!(f.len() == 1 && f[0].code == "idle_bone" && f[0].message.contains("`wing` moves no part"), "{f:?}");
    let source = FIGURE.replace("mirror: true }", "radius: 0.05 }").replace("EXTRA", "").replace("head: [0, 0.04, 0]", "radius: 0.15, head: [0, 0.04, 0]").replace("tail: [0.45, 0.12, 0] }", "tail: [0.45, 0.12, 0], radius: 0.05 }").replace("hand_left", "hand");
    let doc = run(&source).doc;
    let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap();
    let f = check::check(&model, &doc).findings;
    assert!(f.len() == 1 && f[0].code == "loose_skin" && f[0].at.unwrap()[0] < -0.2, "{f:?}");
    let e = program(&FIGURE.replace("EXTRA", "{ name: \"x\", parent: \"hands\", tail: [0, 1, 0] }"), &Map::new()).unwrap_err();
    assert!(e.code == "unknown_part" && e.fix.contains("hand"), "{e:?}");
}

#[test]
fn a_hard_part_goes_whole_with_its_bone() {
    let source = |bone: &str| format!(
        "part(\"skin\", limb([[-1, 1, 0], [0, 1, 0], [1, 1, 0]], 0.1))
part(\"cap\", sphere(0.15).at([0, 1.2, 0]), {{ bone: \"spine\" }})
part(\"plates\", box(0.3, 0.3, 0.3).at([0.5, 1, 0]).mirror(\"x\"), {{ bone: \"{bone}\" }})
rig([{{ name: \"spine\", head: [0, 0.8, 0], tail: [0, 1.1, 0] }}, {{ name: \"arm\", parent: \"spine\", head: [0.1, 1, 0], tail: [1, 1, 0], mirror: true }}])"
    );
    let doc = run(&source("arm")).doc;
    let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap();
    let rig = model.skeleton.as_ref().unwrap();
    let bone = |n: &str| rig.bones.iter().position(|b| b.name == n).unwrap() as u16;
    let of = |n: &str| model.find(n).unwrap();
    assert!(rig.weights[&of("cap")].iter().all(|w| w[0] == (bone("spine"), 1.)));
    let plates = of("plates");
    for (p, w) in model.parts[plates].solid.points.iter().zip(&rig.weights[&plates]) {
        let side = if p.x + model.parts[plates].origin.x > 0. { "arm_right" } else { "arm_left" };
        assert_eq!(w[0], (bone(side), 1.));
    }
    // A plate turned with its bone keeps its shape.
    let bend = [("arm_right".to_owned(), glam::DQuat::from_rotation_z(1.))].into();
    let bent = skin::pose(&model, &bend);
    assert!((bent.parts[plates].solid.volume() - model.parts[plates].solid.volume()).abs() < 1e-9);
    // The skin under them still follows by distance.
    let first: std::collections::BTreeSet<u16> = rig.weights[&of("skin")].iter().map(|w| w[0].0).collect();
    assert!(first.contains(&bone("arm_right")) && first.contains(&bone("arm_left")), "{first:?}");

    let f = program(&source("amr"), &Map::new()).unwrap_err();
    assert!(f.code == "unknown_part" && f.fix.contains("arm"), "{f:?}");
    let f = program("part(\"a\", box(1, 1, 1), { bone: \"head\" })", &Map::new()).unwrap_err();
    assert!(f.message.contains("no rig()"), "{f:?}");
}
#[test]
fn edges_between_one_surface_and_several() {
    let four = built("box(1, 1, 1).bevel({ between: [\"front\", [\"left\", \"right\", \"top\", \"bottom\"]] }, 0.1, { segments: 1 })");
    let one = built("box(1, 1, 1).bevel({ between: [\"front\", \"left\"] }, 0.1, { segments: 1 })");
    assert!((one.volume() - (1. - 0.005)).abs() < 1e-9, "{}", one.volume());
    assert!((0.98..0.983).contains(&four.volume()), "{}", four.volume());
}
