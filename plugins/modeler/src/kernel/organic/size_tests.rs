//! Shapes keep their size through the steps that rebuild their surface. A
//! facet of a round shape stands for a curve that bulges off it. Whatever
//! guesses that curve must not make the shape fatter than the true one.
use crate::kernel::{Solid, check::body::Body, eval, recipe};

fn built(shape: &str) -> Solid {
    let doc = recipe::run(&format!("part(\"p\", {shape})"), &Default::default()).unwrap_or_else(|f| panic!("{shape}\n{f:?}"));
    let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap_or_else(|f| panic!("{shape}\n{f:?}"));
    let s = (*model.parts[0].solid).clone();
    assert!(s.closure().is_closed(), "{shape}");
    s
}
/// How far `a` reaches out of `b` and falls short of it, in shares of `size`.
fn apart(a: &Solid, b: &Solid, size: f64) -> [f64; 2] {
    let reach = |a: &Solid, b: &Solid| {
        let b = Body::new(b);
        let middles = (0..a.triangles.len()).map(|t| a.corners(t).iter().sum::<glam::DVec3>() / 3.);
        a.points.iter().copied().chain(middles).map(|p| b.nearest(p, f64::INFINITY).unwrap().signed).fold(0., f64::max) / size
    };
    [reach(a, b), reach(b, a)]
}

/// Every basic shape, its smallest half thickness, and the shares of that by
/// which a rebuilt one may stand outside the true curve and inside it.
const SHAPES: [(&str, f64, [f64; 2]); 19] = [
    ("box(0.3, 0.1, 0.2)", 0.05, [0.01, 0.01]),
    ("box(0.3, 0.1, 0.2, { round: 0.02 })", 0.05, [0.01, 0.03]),
    // A blend rounds off the knife edge.
    ("wedge(0.2, 0.1, 0.3)", 0.05, [0.01, 0.12]),
    ("cylinder(0.05, 0.4)", 0.05, [0.01, 0.03]),
    ("cylinder(0.3, 0.04)", 0.02, [0.04, 0.04]),
    ("cylinder(0.05, 0.3, { top: 0.02 })", 0.02, [0.02, 0.03]),
    ("tube(0.1, 0.03, 0.4)", 0.015, [0.04, 0.05]),
    ("sphere(0.1)", 0.1, [0.01, 0.02]),
    ("capsule(0.04, 0.5)", 0.04, [0.01, 0.03]),
    ("torus(0.2, 0.04)", 0.04, [0.02, 0.02]),
    ("extrude(rect(0.2, 0.1, { round: 0.02 }), 0.3)", 0.05, [0.02, 0.02]),
    ("limb([[0, 0, 0], [0, 0.5, 0]], [0.04, 0.04])", 0.04, [0.01, 0.03]),
    ("limb([[0, 0, 0], [0, 0.5, 0]], [0.06, 0.03])", 0.03, [0.03, 0.03]),
    ("limb([[0, 0, 0], [0, 0.3, 0], [0.2, 0.5, 0]], 0.04)", 0.04, [0.04, 0.04]),
    // Eight sides fall short of the circle by 8 percent, and a ball of them by 14.
    ("limb([[0, 0, 0], [0, 0.06, 0]], [0.005, 0.005])", 0.005, [0.03, 0.07]),
    ("limb([[0, 0, 0], [0, 0.5, 0]], [0.04, 0.04], { segments: 8 })", 0.04, [0.03, 0.07]),
    ("sphere(0.1, { segments: 8 })", 0.1, [0.03, 0.06]),
    ("capsule(0.04, 0.5, { segments: 8 })", 0.04, [0.03, 0.07]),
    ("cylinder(0.05, 0.4, { segments: 8 })", 0.05, [0.08, 0.09]),
];
/// The same shape with facets so small that they are the curve.
fn exact(shape: &str) -> Solid {
    let fine = shape.replace(", { segments: 8 }", "");
    let round = !fine.starts_with("box") && !fine.starts_with("wedge") && !fine.starts_with("extrude");
    built(&match (round, fine.strip_suffix(" })")) {
        (true, Some(start)) => format!("{start}, segments: 128 }})"),
        (true, None) => format!("{}, {{ segments: 128 }})", &fine[..fine.len() - 1]),
        (false, Some(start)) if fine.starts_with("box") => format!("{start}, segments: 32 }})"),
        _ => fine,
    })
}

/// Print what is wrong for all shapes at once, then fail.
fn all(check: impl Fn(&str, &Solid, f64, [f64; 2]) -> Option<String>) {
    let wrong: Vec<String> = SHAPES.iter().filter_map(|&(shape, thick, most)| check(shape, &exact(shape), thick, most)).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_blend_of_one_shape_has_its_size() {
    all(|shape, truth, thick, most| {
        let made = built(&format!("blend([{shape}], {})", thick * 0.2));
        let [out, short] = apart(&made, truth, thick);
        (out > most[0] || short > most[1]).then(|| format!("{shape}: {out:.3} outside, {short:.3} short"))
    });
}
#[test]
fn relief_goes_no_further_than_asked() {
    all(|shape, truth, thick, most| {
        let made = built(&format!("{shape}.displace({}, {thick}, {{ detail: 1 }})", thick * 0.02));
        let [out, short] = apart(&made, truth, thick);
        (out > most[0] + 0.02 || short > most[1] + 0.02).then(|| format!("{shape}: {out:.3} outside, {short:.3} short"))
    });
}
#[test]
fn fewer_triangles_hold_the_same_volume() {
    all(|shape, truth, thick, most| {
        let ready = built(shape);
        // Twenty four triangles are no ball.
        let half = (ready.triangles.len() / 2).max(60);
        let made = built(&format!("{shape}.reduce({half})"));
        let soft = built(&format!("blend([{shape}], {}).reduce(1200)", thick * 0.2));
        let share = [made.volume() / ready.volume(), soft.volume() / truth.volume()];
        let [out, _] = apart(&soft, truth, thick);
        (share.iter().any(|v| (v - 1.).abs() > 0.035) || out > most[0] + 0.08).then(|| format!("{shape}: volumes {share:.4?}, {out:.3} outside"))
    });
}
#[test]
fn a_reduced_limb_is_as_thick_as_before() {
    for (shape, r) in [("limb([[0, 0, 0], [0, 0.5, 0]], [0.04, 0.04])", 0.04), ("capsule(0.04, 0.5)", 0.04)] {
        let s = built(&format!("{shape}.reduce(200)"));
        let b = s.bounds().unwrap().size();
        assert!((b.x / (2. * r) - 1.).abs() < 0.05 && (b.z / (2. * r) - 1.).abs() < 0.05, "{shape}: {b}");
    }
}
#[test]
fn relief_on_a_coarse_ball_does_not_fold() {
    let ball = |segments: u32| format!("sphere(0.1, {{ segments: {segments} }}).displace(0.1 / 30, 0.1 / 3)");
    let (coarse, fine) = (built(&ball(8)), built(&ball(64)));
    assert!((coarse.area() / fine.area() - 1.).abs() < 0.05, "{} against {}", coarse.area(), fine.area());
    let thin = |s: &Solid| (0..s.triangles.len()).filter(|&t| super::remesh::quality(&s.points, &[s.triangles[t]]).1 < 1.).count();
    assert_eq!((thin(&coarse), thin(&fine)), (0, 0));
    // The facets of a pyramid do meet at corners, and they stay.
    let sharp = built("cylinder(0.1, 0.2, { top: 0, segments: 8 }).displace(0.0005, 0.02)");
    assert!((sharp.volume() / built("cylinder(0.1, 0.2, { top: 0, segments: 64 })").volume() - 1.).abs() < 0.06);
    // A cut through the relief used to run for minutes.
    let cut = built(&format!("{}.cut(box(0.1, 0.1, 0.1).move([0.08, 0.05, 0]))", ball(8)));
    assert!(cut.volume() < coarse.volume());
}
#[test]
fn relief_too_fine_for_triangles_is_refused_at_once_with_a_size_that_works() {
    let hydrant = |options: &str| recipe::run(&format!("part(\"p\", cylinder(0.1, 0.8).displace(0.0004, {options}))"), &Default::default()).unwrap();
    let make = |options: &str| eval::evaluate(&hydrant(options), &mut Default::default());
    let e = make("0.006").unwrap_err();
    assert!(e.code == "displace_too_fine" && e.message.contains("material") && e.message.contains("relief"), "{e}");
    let size = e.fix.strip_prefix("size: ").unwrap();
    let (m, _) = make(size).unwrap_or_else(|e| panic!("{e}"));
    assert!((60_000..120_000).contains(&m.triangles()), "{}", m.triangles());
    // Fewer layers are the other way out.
    let e = make("0.02, { detail: 4 }").unwrap_err();
    assert!(e.fix.starts_with("detail: 1, or size: "), "{}", e.fix);
}
#[test]
fn relief_in_a_groove_as_wide_as_its_triangles_comes_to_an_end() {
    let grooves = "union(...range(8).map((i) => capsule(0.0027, 0.2).move([0.1, 0.1, 0]).turn(\"y\", i * 45)))";
    let made = built(&format!("cylinder(0.1, 0.3, {{ segments: 64 }}).move([0, 0.15, 0]).cut({grooves}).displace(0.0004, 0.014)"));
    let need = made.area() / (0.43 * 0.0035 * 0.0035);
    assert!((made.triangles.len() as f64) < 1.5 * need, "{} for {need:.0}", made.triangles.len());
}
