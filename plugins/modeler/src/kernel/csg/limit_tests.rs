//! Work that could take minutes or all memory is refused after a quick count.
//! The times allowed are long, for busy machines. All of it takes a few seconds.
use super::{room::room, tests::cuboid, *};
use std::time::Instant;

fn shape(op: serde_json::Value) -> Solid {
    crate::kernel::shapes::build(&serde_json::from_value(op).unwrap()).unwrap()
}
/// Copies in one solid, not joined, each a step further on.
fn pile(one: &Solid, count: usize, step: DVec3) -> Solid {
    let mut out = one.clone();
    for i in 1..count {
        let mut next = one.clone();
        next.transform(DAffine3::from_translation(step * i as f64));
        out.append(&next);
    }
    out
}

#[test]
fn a_solid_that_crosses_itself_everywhere_is_refused_at_once() {
    let corner = cuboid([-0.1; 3], [0.1; 3]);
    let some = pile(&cuboid([0.; 3], [1.; 3]), 12, DVec3::new(0.01, 0.0013, 0.0037));
    assert!(cut(&some, &[&corner], None).unwrap().closure().is_closed());
    // The exact engine needs half a minute for this one, and minutes and
    // gigabytes for a finely crumpled ball.
    let many = pile(&cuboid([0.; 3], [1.; 3]), 220, DVec3::new(0.003, 0.0004, 0.0011));
    let start = Instant::now();
    let e = cut(&many, &[&corner], None).unwrap_err();
    assert_eq!(e.code, "shape_tangled", "{e}");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}
#[test]
fn room_is_the_radius_of_the_largest_ball_inside() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.02 * b, "{a} and {b}");
    let bar = cuboid([0.; 3], [1., 0.1, 0.1]);
    near(room(&bar, &[false; 6], f64::INFINITY).depth, 0.05);
    let open: Vec<bool> = bar.surfaces.iter().map(|s| s.name == "top").collect();
    near(room(&bar, &open, f64::INFINITY).depth, 0.05);
    // Without a lid the middle of the ball may lie in the opening.
    let flat = cuboid([0.; 3], [1., 0.1, 1.]);
    near(room(&flat, &open, f64::INFINITY).depth, 0.1);
    near(room(&shape(serde_json::json!({ "op": "sphere", "radius": 0.5, "segments": 48 })), &[false], f64::INFINITY).depth, 0.499);
}
#[test]
fn walls_that_fill_a_shape_of_many_curves_are_refused_at_once() {
    // Three rings run through each other, thinner than twice the wall.
    let ring = shape(serde_json::json!({ "op": "torus", "radius": 8.2, "tube": 1.56 }));
    let rings: Vec<Solid> = (0..3)
        .map(|i| {
            let mut r = ring.clone();
            let turn = DAffine3::from_rotation_y(f64::from(i) * std::f64::consts::TAU / 3.);
            r.transform(turn * DAffine3::from_translation(DVec3::X * 2.));
            r
        })
        .collect();
    let rings = union(&rings.iter().collect::<Vec<_>>()).unwrap();
    let start = Instant::now();
    let e = shell(&rings, 2.5, &[]).unwrap_err();
    assert_eq!(e.code, "shell_too_thick", "{e}");
    let wall: f64 = e.fix.split(['`', ' ']).find_map(|w| w.parse().ok()).unwrap();
    assert!((0.5..1.56).contains(&wall), "{e}");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}
#[test]
fn a_shape_with_too_many_faces_to_move_is_hollowed_by_distance() {
    let ball = shape(serde_json::json!({ "op": "sphere", "radius": 0.3, "segments": 256 }));
    let both = union(&[&ball, &cuboid([-0.25, -0.02, -0.4], [0.25, 0.02, 0.])]).unwrap();
    let start = Instant::now();
    let (hollow, off) = shell_noted(&both, 0.03, &[]).unwrap();
    assert!(hollow.closure().is_closed() && off.is_some(), "{off:?}");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}
#[test]
fn a_miss_between_dense_shapes_is_measured_quickly() {
    // Two rings linked like a chain: their boxes overlap, so nothing is told
    // apart by its box alone.
    let ring = shape(serde_json::json!({ "op": "torus", "radius": 1.0, "tube": 0.2, "segments": 256 }));
    let mut other = ring.clone();
    other.transform(DAffine3::from_translation(DVec3::X) * DAffine3::from_rotation_x(std::f64::consts::FRAC_PI_2));
    let start = Instant::now();
    let e = cut(&ring, &[&other], None).unwrap_err();
    assert_eq!(e.code, "cut_missed", "{e}");
    // The flat sides of the rings come a little closer than round ones would.
    let gap: f64 = e.message.split("solid by ").nth(1).and_then(|m| m.split(' ').next()).unwrap().parse().unwrap();
    assert!((599. ..600.1).contains(&gap), "{e}");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}
#[test]
fn a_finely_faceted_drum_with_wide_bevels_does_not_keep_a_shell_busy() {
    let recipe = "part(\"p\", cylinder(0.0048, 0.01, { segments: 400 }).bevel(\"convex\", 0.01, { segments: 1, fit: true }).shell(0.0004))";
    let doc = crate::kernel::recipe::program(recipe, &Default::default()).unwrap().doc;
    let start = Instant::now();
    match crate::kernel::eval::evaluate(&doc, &mut Default::default()) {
        Ok((m, _)) => assert!(m.parts[0].solid.closure().is_closed()),
        Err(e) => assert_eq!((e.code.as_str(), e.line), ("shell_too_detailed", Some(1)), "{e}"),
    }
    assert!(start.elapsed().as_secs() < 100, "{:?}", start.elapsed());
}
