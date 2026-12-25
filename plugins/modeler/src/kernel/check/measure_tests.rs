//! Single measurements against shapes whose answers are known.
use super::{fixtures::*, measure::*};
use crate::kernel::doc::JointKind;
use glam::DVec3;

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6 + b.abs() * 1e-6, "{a} is not {b}");
}

#[test]
fn distance_follows_the_pose() {
    let slide = jointed("drawer", block([1.; 3], [1.25, 0., 0.]), JointKind::Slider, DVec3::X, [0.; 3], [-1., 1.]);
    let m = model(vec![part("body", block([1.; 3], [0.; 3])), slide]);
    let d = distance(&m, "body", "drawer", &Pose::new()).unwrap();
    near(d.distance, 0.25);
    assert!(d.depth.is_none() && d.message.contains("250 mm"), "{}", d.message);
    near(d.to[0] - d.from[0], 0.25);
    let at = |x: f64| distance(&m, "body", "drawer", &[("drawer".to_owned(), x)].into()).unwrap();
    assert!(at(-0.25).depth.is_none() && at(-0.25).message.contains("touches"));
    let deep = at(-0.35);
    assert_eq!(deep.distance, 0.);
    assert!((deep.depth.unwrap() - 0.1).abs() < 2e-3, "{:?}", deep.depth);
}
#[test]
fn unknown_parts_get_a_suggestion() {
    let m = model(vec![part("body", block([1.; 3], [0.; 3])), part("wheel", block([1.; 3], [3., 0., 0.]))]);
    let e = distance(&m, "body", "whel", &Pose::new()).unwrap_err();
    assert!(e.code == "unknown_part" && format!("{e:?}").contains("Use `wheel`"), "{e:?}");
    assert_eq!(distance(&m, "body", "body", &Pose::new()).unwrap_err().code, "same_part");
}
#[test]
fn a_section_has_outlines_with_holes() {
    let m = model(vec![part("pipe", pipe(0.5, 0.4, 2., 64, [0., 1., 0.])), part("block", block([1.; 3], [3., 0.5, 0.]))]);
    let s = section(&m, DVec3::new(0., 0.3, 0.), DVec3::Y, &Pose::new()).unwrap();
    assert_eq!(s.parts.len(), 2);
    let ring = |r: f64| 32. * r * r * (std::f64::consts::TAU / 64.).sin();
    near(s.parts[0].area, ring(0.5) - ring(0.4));
    let mut areas: Vec<f64> = s.parts[0].loops.iter().map(|l| l.area).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 2);
    near(areas[0], -ring(0.4));
    // A square has four corners, though its sides are cut into triangles.
    assert_eq!(s.parts[1].loops[0].points.len(), 4);
    near(s.area, s.parts[0].area + 1.);
    // Bounds count along u and v from the origin asked for.
    let x = [DVec3::from(s.u).x, DVec3::from(s.v).x];
    let k = usize::from(x[1].abs() > 0.5);
    let ends = [s.parts[1].bounds[0][k] * x[k], s.parts[1].bounds[1][k] * x[k]];
    near(ends[0].min(ends[1]), 2.5);
    // Through corners exactly, slanted, and past everything.
    let cube = model(vec![part("block", block([1.; 3], [0.; 3]))]);
    let cut = |at: DVec3, n: DVec3| section(&cube, at, n, &Pose::new()).unwrap();
    near(cut(DVec3::ZERO, DVec3::new(1., 1., 0.)).area, 2f64.sqrt());
    near(cut(DVec3::ZERO, DVec3::ONE).area, 0.75 * 3f64.sqrt());
    assert!(cut(DVec3::Y * 2., DVec3::Y).parts.is_empty());
    assert_eq!(section(&cube, DVec3::ZERO, DVec3::ZERO, &Pose::new()).unwrap_err().code, "bad_normal");
}
#[test]
fn thickness_goes_straight_through_the_wall() {
    let mut p = part("pipe", pipe(0.5, 0.45, 2., 64, [0.; 3]));
    p.origin = DVec3::new(0., 1., 0.);
    let m = model(vec![p]);
    let t = thickness(&m, "pipe", DVec3::new(0.7, 1.2, 0.)).unwrap();
    assert!((t.thickness - 0.05).abs() < 1e-3, "{t:?}");
    assert_eq!((&t.surface[..], &t.opposite[..]), ("side", "bore"));
    assert!((t.at[0] - 0.5).abs() < 1e-2 && (t.at[1] - 1.2).abs() < 1e-6);
}
#[test]
fn the_table_lists_what_differs() {
    let lid = jointed("lid", block([1., 0.1, 1.], [0., 1.05, 0.]), JointKind::Hinge, DVec3::X, [0., 1., 0.5], [-90., 0.]);
    let t = table(&model(vec![part("body", block([1.; 3], [0., 0.5, 0.])), lid]));
    let (body, lid) = (&t[0], &t[1]);
    assert_eq!((&body["name"], &body["triangles"], &body["volume"]), (&"body".into(), &12.into(), &1.0.into()));
    assert!(body.get("parent").is_none() && body.get("closed").is_none());
    assert_eq!((&lid["parent"], &lid["joint"], &lid["touching"][0]), (&"body".into(), &"hinge".into(), &"body".into()));
    assert_eq!(lid["center"], serde_json::json!([0.0, 1.05, 0.0]));
}
#[test]
fn a_point_near_a_face_two_shells_share_is_inside() {
    let stack = both(block([1.; 3], [0., 0.5, 0.]), &block([1.; 3], [0., -0.5, 0.]));
    let body = super::body::Body::new(&stack);
    let at = |y: f64| body.nearest(DVec3::new(0.1, y, 0.2), f64::INFINITY).unwrap().signed;
    near(at(0.1), -0.1);
    near(at(-0.1), -0.1);
    near(at(1.1), 0.1);
}
