use super::{
    tests::{at, cuboid, cylinder, sound},
    *,
};
use crate::kernel::organic;

/// The least and greatest distance from the inside to the closed faces.
fn walls(outside: &Solid, hollow: &Solid, open: &[&str]) -> [f64; 2] {
    let shut: Vec<[DVec3; 3]> = (0..outside.triangles.len())
        .filter(|&t| !open.iter().any(|q| outside.surfaces[outside.owner[t] as usize].answers(q)))
        .map(|t| outside.corners(t))
        .collect();
    let mut range = [f64::MAX, 0.];
    for t in 0..hollow.triangles.len() {
        if hollow.surfaces[hollow.owner[t] as usize].name.starts_with("inner.") {
            let [a, b, c] = hollow.corners(t);
            for p in [a, b, c, (a + b) * 0.5, (a + b + c) / 3.] {
                let d = shut.iter().map(|&f| near::on_triangle(p, f).distance(p)).fold(f64::MAX, f64::min);
                range = [range[0].min(d), range[1].max(d)];
            }
        }
    }
    range
}
fn even(outside: &Solid, wall: f64, open: &[&str]) -> Solid {
    let s = shell(outside, wall, &open.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    sound(&s);
    let [low, high] = walls(outside, &s, open);
    assert!((low - wall).abs() < 1e-3 * wall && (high - wall).abs() < 1e-2 * wall, "{low} to {high}, not {wall}");
    s
}

#[test]
fn a_box_opens_at_the_top() {
    let a = cuboid([0.; 3], [2., 1., 1.]);
    let s = even(&a, 0.1, &["top"]);
    assert!((s.volume() - (2. - 1.8 * 0.8 * 0.9)).abs() < 1e-9);
    assert_eq!(s.points.len(), 16);
    assert!(s.surfaces.iter().any(|x| x.name == "inner.bottom" && x.kind == SurfaceKind::Flat));
    assert!(!s.surfaces.iter().any(|x| x.name == "inner.top"));
}
#[test]
fn a_turned_box_with_two_openings_keeps_flat_walls() {
    let mut a = cuboid([0.; 3], [2., 1., 1.]);
    a.transform(DAffine3::from_axis_angle(DVec3::new(1., 2., 3.).normalize(), 0.7));
    assert_eq!(even(&a, 0.1, &["top", "left"]).points.len(), 16);
}
#[test]
fn round_and_cut_shapes_have_even_walls() {
    let can = cylinder(0.5, 0., 1., 48);
    assert_eq!(even(&can, 0.05, &["top"]).points.len(), 4 * 48);
    assert_eq!(even(&can, 0.05, &[]).shells().len(), 2);
    let drilled = cut(&cuboid([-1., 0., -1.], [1., 1., 1.]), &[&cylinder(0.3, -1., 2., 32)], Some("bore")).unwrap();
    even(&drilled, 0.1, &["bottom"]);
    even(&drilled, 0.1, &["bore"]);
}
#[test]
fn inner_corners_stay_sharp() {
    let ell = union(&[&cuboid([0.; 3], [2., 1., 1.]), &cuboid([0.; 3], [1., 1., 3.])]).unwrap();
    let s = shell(&ell, 0.1, &["top".into()]).unwrap();
    sound(&s);
    assert_eq!(s.points.len(), 24);
    assert!((s.volume() - (4. - (1.8 * 0.8 + 0.8 * 2.) * 0.9)).abs() < 1e-9);
}
#[test]
fn walls_thicker_than_a_rounded_edge_meet_in_a_sharp_corner() {
    // A box whose upright edges are cut back by less than the wall.
    let mut a = cuboid([-1., 0., -1.], [1., 1., 1.]);
    for (x, z) in [(1., 1.), (1., -1.), (-1., 1.), (-1., -1.)] {
        a = slice(&a, DVec3::new(x, 0., z) * 0.98, DVec3::new(-x, 0., -z), Some("chamfer")).unwrap();
    }
    let s = even(&a, 0.2, &["top"]);
    assert_eq!(s.points.len(), 16 + 8);
}
#[test]
fn a_thin_arm_stays_solid() {
    let body = cylinder(0.5, 0., 1., 32);
    let mut arm = cuboid([0.3, 0.3, -0.05], [0.9, 0.4, 0.05]);
    arm.surfaces.iter_mut().for_each(|s| s.name = format!("arm.{}", s.name));
    arm.surfaces.iter_mut().filter(|s| s.name == "arm.top").for_each(|s| s.name = "arm.upper".into());
    let both = union(&[&body, &arm]).unwrap();
    let s = even(&both, 0.06, &["top"]);
    let cup = shell(&body, 0.06, &["top".into()]).unwrap();
    assert!((s.volume() - cup.volume() - (both.volume() - body.volume())).abs() < 1e-6);
}
#[test]
fn faults_say_what_would_work() {
    let bar = cuboid([0.; 3], [1., 0.1, 0.1]);
    let e = shell(&bar, 0.06, &[]).unwrap_err();
    assert!(e.code == "shell_too_thick" && e.message.contains("100 mm across"), "{e}");
    let wall: f64 = e.fix.split(['`', ' ']).find_map(|w| w.parse().ok()).unwrap();
    sound(&shell(&bar, wall, &[]).unwrap());
    let e = shell(&bar, 0.01, &["topp".into()]).unwrap_err();
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("no_surface", "`top`"));
    assert_eq!(shell(&bar, 0., &[]).unwrap_err().code, "shell_wall");
    assert_eq!(shell(&bar, f64::NAN, &[]).unwrap_err().code, "shell_wall");
    let boss = union(&[&cuboid([0.; 3], [1., 1., 1.]), &at(cylinder(0.05, 0.9, 1.5, 16), 0.5, 0., 0.5)]).unwrap();
    let mut named = boss.clone();
    let tip = (0..named.triangles.len()).find(|&t| named.corners(t).iter().all(|p| p.y > 1.4)).unwrap();
    named.surfaces[boss.owner[tip] as usize].name = "tip".into();
    let e = shell(&named, 0.06, &["tip".into()]).unwrap_err();
    assert!(e.code == "shell_opening" && e.message.contains("`tip`"), "{e}");
}
#[test]
fn crowded_corners_do_not_thin_the_wall() {
    // Four faces and more meet where one round shape runs through another.
    let mut bore = cylinder(0.2, -2., 2., 24);
    bore.transform(DAffine3::from_translation(DVec3::Y) * DAffine3::from_rotation_x(std::f64::consts::FRAC_PI_2));
    let pipe = cut(&cylinder(0.6, 0., 2., 48), &[&bore], Some("bore")).unwrap();
    for wall in [0.05, 0.18] {
        let s = shell(&pipe, wall, &["top".into()]).unwrap();
        sound(&s);
        let low = walls(&pipe, &s, &["top"])[0];
        assert!(low > 0.98 * wall, "{low} for {wall}");
    }
}
#[test]
fn a_bar_between_two_boxes_stays_solid_without_a_flap() {
    let parts = [cuboid([0.; 3], [1.; 3]), cuboid([0.9, 0.45, 0.45], [3., 0.55, 0.55]), cuboid([3., 0., 0.], [4., 1., 1.])];
    let s = even(&union(&parts.iter().collect::<Vec<_>>()).unwrap(), 0.1, &[]);
    assert!((s.volume() - (2.02 - 2. * 0.512)).abs() < 1e-9);
}
/// Build a shape from its operation, bevelled or not.
fn shape(op: serde_json::Value) -> Solid {
    crate::kernel::shapes::build(&serde_json::from_value(op).unwrap()).unwrap()
}
#[test]
fn a_rounded_box_opens_with_an_even_wall() {
    // The round leans over the opening, and used to close it for a thick wall.
    let a = shape(serde_json::json!({ "op": "box", "size": [1., 0.6, 0.8], "round": 0.05 }));
    for wall in [0.01, 0.03, 0.08] {
        let s = shell(&a, wall, &["top".into()]).unwrap();
        sound(&s);
        assert_eq!(s.shells().len(), 1);
        let [low, high] = walls(&a, &s, &["top"]);
        assert!(low > 0.98 * wall, "{low} for {wall}");
        assert!(high < 1.6 * wall, "{high} for {wall}");
    }
}
#[test]
fn a_bent_pipe_with_tight_folds_keeps_its_walls() {
    let a = shape(serde_json::json!({
        "op": "sweep", "profile": { "kind": "circle", "radius": 0.12 },
        "path": { "kind": "spline", "points": [[0., 0., 0.], [0.3, 0.5, 0.2], [0.8, 0.6, 0.]] }, "scale": [1., 0.6]
    }));
    for wall in [0.02, 0.06, 0.08] {
        let s = shell(&a, wall, &[]).unwrap();
        assert!(s.closure().is_closed());
        assert!(s.volume() < a.volume());
        let low = walls(&a, &s, &[])[0];
        assert!(low > 0.98 * wall, "{low} for {wall}");
    }
}
#[test]
fn a_dome_joined_to_a_box_can_be_opened() {
    // The dome meets the box in a ring of crowded corners, and thick walls
    // run past each other there.
    let mut dome = shape(serde_json::json!({ "op": "sphere", "radius": 0.3 }));
    dome.transform(DAffine3::from_translation(DVec3::Y * 0.5));
    let a = union(&[&cuboid([-0.4, 0., -0.4], [0.4, 0.5, 0.4]), &dome]).unwrap();
    for wall in [0.03, 0.06] {
        let s = shell(&a, wall, &["bottom".into()]).unwrap();
        sound(&s);
        let low = walls(&a, &s, &["bottom"])[0];
        assert!(low > 0.95 * wall, "{low} for {wall}");
    }
}
/// Shapes whose moved faces do not meet: the inside comes from the distance to
/// all of them. No folds, no cracks, and as even as it says.
fn rounded(outside: &Solid, wall: f64, open: &[&str]) {
    let names: Vec<String> = open.iter().map(|s| s.to_string()).collect();
    let (s, off) = shell_noted(outside, wall, &names).unwrap();
    let off = off.expect("the moved faces met after all");
    sound(&s);
    assert_eq!(clean::folds(&s), 0);
    assert!(!kernel::crosses(&s).unwrap());
    assert_eq!(s.shells().len(), if open.is_empty() { 2 } else { 1 });
    let [low, high] = walls(outside, &s, open);
    // The claim is made from many points, and this looks at others.
    assert!(off <= organic::EVEN * wall, "{off}");
    assert!(low > wall - off * 1.1 && high < wall + off * 1.1, "{low} to {high}, not {wall} within {off}");
}
#[test]
fn a_neck_on_a_round_tank_hollows_cleanly() {
    // They meet in a ring of thin facets.
    let mut neck = shape(serde_json::json!({ "op": "cylinder", "radius": 0.12, "height": 0.4 }));
    neck.transform(DAffine3::from_translation(DVec3::new(0.1, 0.3, 0.)));
    let tank = shape(serde_json::json!({ "op": "capsule", "radius": 0.3, "height": 1.2, "axis": "x" }));
    rounded(&union(&[&tank, &neck]).unwrap(), 0.08, &["top"]);
}
#[test]
fn a_boat_hollows_cleanly() {
    let rib = |points: [[f64; 2]; 3], z: f64| {
        serde_json::json!({ "profile": { "kind": "polygon", "points": points }, "at": [0, 0, z], "rotate": [-90, 0, 0] })
    };
    let ribs = [
        rib([[-0.3, 0.], [0., -0.2], [0.3, 0.]], 0.),
        rib([[-0.4, 0.05], [0., -0.3], [0.4, 0.05]], 0.6),
        rib([[-0.05, 0.1], [0., -0.05], [0.05, 0.1]], 1.2),
    ];
    rounded(&shape(serde_json::json!({ "op": "loft", "sections": ribs, "smooth": true })), 0.03, &["top"]);
}
#[test]
fn a_box_with_a_ball_cut_out_of_it_hollows_cleanly() {
    let mut ball = shape(serde_json::json!({ "op": "sphere", "radius": 0.3 }));
    ball.transform(DAffine3::from_translation(DVec3::new(0.4, 0.3, 0.4)));
    let a = cut(&cuboid([-0.4, -0.3, -0.4], [0.4, 0.3, 0.4]), &[&ball], Some("bite")).unwrap();
    rounded(&a, 0.08, &[]);
}
#[test]
fn crossing_bores_leave_two_rooms() {
    let mut bore = cylinder(0.15, -1., 1., 48);
    let first = cut(&cuboid([-0.5, -0.3, -0.4], [0.5, 0.3, 0.4]), &[&bore], Some("bore")).unwrap();
    bore.transform(DAffine3::from_rotation_z(std::f64::consts::FRAC_PI_2));
    let both = cut(&first, &[&bore], Some("cross")).unwrap();
    let (s, off) = shell_noted(&both, 0.08, &[]).unwrap();
    sound(&s);
    assert_eq!((s.shells().len(), off), (3, None));
}
#[test]
fn a_wall_that_closes_its_opening_is_refused_the_round_way_too() {
    let mut brim = cuboid([-0.25, -0.025, -0.15], [0.25, 0.025, 0.15]);
    brim.transform(DAffine3::from_translation(DVec3::new(0., 0., -0.25)));
    let cap = union(&[&shape(serde_json::json!({ "op": "sphere", "radius": 0.3 })), &brim]).unwrap();
    let cap = slice(&cap, DVec3::new(0., -0.1, 0.), DVec3::Y, None).unwrap();
    let fault = shell(&cap, 0.08, &["top".into()]).unwrap_err();
    assert_eq!(fault.code, "shell_opening", "{fault}");
}
