use super::{testing::*, *};
use crate::kernel::doc::{Anchor, Axis, Layout, Place};
use crate::kernel::solid::{Surface, SurfaceKind};
use std::f64::consts::PI;

const SIX: [&str; 6] = ["top", "bottom", "front", "back", "left", "right"];
fn at(name: &str) -> Anchor {
    Anchor { at: name.into(), ..Anchor::default() }
}
fn slid(name: &str, uv: [f64; 2]) -> Anchor {
    Anchor { uv: Some(uv), ..at(name) }
}
fn on(shape: &Shape, name: &str) -> Frame {
    frame(&at(name), Some(shape)).unwrap()
}
#[track_caller]
fn near(a: DVec3, b: impl Into<DVec3>) {
    let b = b.into();
    assert!(a.distance(b) < 1e-6, "{a} is not {b}");
}
#[track_caller]
fn square(f: Frame) {
    near(f.u.cross(f.v), f.normal);
    assert!((f.u.length() - 1.).abs() < 1e-12 && f.u.dot(f.v).abs() < 1e-12);
}

#[test]
fn sides_follow_the_table() {
    let s = cube([2., 4., 6.]);
    for (name, point, u, v) in [
        ("front", [0., 0., -3.], [-1., 0., 0.], [0., 1., 0.]),
        ("back", [0., 0., 3.], [1., 0., 0.], [0., 1., 0.]),
        ("right", [1., 0., 0.], [0., 0., -1.], [0., 1., 0.]),
        ("left", [-1., 0., 0.], [0., 0., 1.], [0., 1., 0.]),
        ("top", [0., 2., 0.], [-1., 0., 0.], [0., 0., 1.]),
        ("bottom", [0., -2., 0.], [1., 0., 0.], [0., 0., 1.]),
    ] {
        for at in [name.to_owned(), format!("surface:{name}")] {
            let f = on(&s, &at);
            square(f);
            assert_eq!((f.point, f.normal), (point.into(), DVec3::from(point).normalize()), "{at}");
            assert_eq!((f.u, f.v), (u.into(), v.into()), "{at}");
        }
        let f = frame(&slid(name, [1., 0.]), Some(&s)).unwrap();
        let half = DVec3::new(1., 2., 3.);
        near(f.point, DVec3::from(point) + (DVec3::from(u) - DVec3::from(v)) * half);
    }
    assert_eq!(on(&s, "center").point, DVec3::ZERO);
}

#[test]
fn a_tilted_surface_gives_its_true_plane() {
    let mut s = cube([2., 0.2, 1.]);
    transform(&mut s, DAffine3::from_mat3_translation(rotation(DVec3::Z, 30.), DVec3::new(5., 1., 0.)));
    // The side is level because it belongs to the bounds. The surface is not.
    assert_eq!(on(&s, "top").normal, DVec3::Y);
    let f = on(&s, "surface:top");
    square(f);
    let n = DVec3::new(-0.5, 3f64.sqrt() / 2., 0.);
    near(f.normal, n);
    near(f.point, DVec3::new(5., 1., 0.) + n * 0.1);
    // `v` climbs the slope, so sliding up it moves along +X.
    near(f.v, [3f64.sqrt() / 2., 0.5, 0.]);
    let high = frame(&slid("surface:top", [0.5, 1.]), Some(&s)).unwrap();
    near(high.point, f.point + f.v);
}

#[test]
fn holes_and_pegs_give_the_free_end_of_their_axis() {
    let mut s = blind(0.1);
    near(on(&s, "bore").point, [0., 0.5, 0.]);
    near(on(&s, "bore.side").normal, DVec3::Y);
    near(on(&s, "bore.bottom").point, [0., 0.1, 0.]);
    near(on(&s, "side").point, [0., 0.5, 0.]);
    // Upside down the opening faces down, and it still wins over the floor.
    transform(&mut s, DAffine3::from_mat3(rotation(DVec3::X, 180.)));
    near(on(&s, "bore").point, [0., -0.5, 0.]);
    near(on(&s, "bore").normal, -DVec3::Y);
    // Lying down, both ends of the outer wall are free and the front wins.
    transform(&mut s, DAffine3::from_mat3(rotation(DVec3::X, 90.)));
    near(on(&s, "surface:side").normal, -DVec3::Z);
    near(on(&s, "surface:side").point, [0., 0., -0.5]);
}

#[test]
fn uv_walks_around_a_round_wall() {
    let s = drum(0.5, 2., 48);
    for (u, n) in [(0.5, -DVec3::Z), (0.25, DVec3::X), (0.75, -DVec3::X), (0., DVec3::Z), (1., DVec3::Z)] {
        let f = frame(&slid("side", [u, 0.75]), Some(&s)).unwrap();
        square(f);
        near(f.normal, n);
        near(f.v, DVec3::Y);
        near(f.point, n * 0.5 + DVec3::Y * 0.5);
    }
    // Between vertices the point lies on the facet and the normal stays round.
    let f = frame(&slid("side", [0.513, 0.]), Some(&s)).unwrap();
    let a = 0.013 * 2. * PI;
    assert!(f.normal.distance(DVec3::new(-a.sin(), 0., -a.cos())) < 2e-3, "{}", f.normal);
    assert!((0.498..=0.5).contains(&f.point.with_y(0.).length()));
    // Inside a bore the wall faces its axis, and right is the other way.
    let hole = blind(-0.2);
    let f = frame(&slid("bore.side", [0.5, 0.5]), Some(&hole)).unwrap();
    near(f.point, [0., 0.15, -0.25]);
    near(f.normal, DVec3::Z);
    let right = frame(&slid("bore.side", [0.6, 0.5]), Some(&hole)).unwrap();
    assert!((right.point - f.point).dot(f.u) > 0.1);
}

#[test]
fn balls_cones_and_arcs_have_sensible_anchors() {
    let s = ball(2.);
    near(on(&s, "side").point, [0., 2., 0.]);
    near(on(&s, "side").normal, DVec3::Y);
    let f = frame(&slid("side", [0.5, 0.5]), Some(&s)).unwrap();
    near(f.point, [0., 0., -2.]);
    near(f.normal, -DVec3::Z);
    let cone = lathe(&[[1., 0.], [0.5, 1.]], &["side"], false, 64);
    near(on(&cone, "side").point, [0., 1., 0.]);
    let f = frame(&slid("side", [0.5, 0.5]), Some(&cone)).unwrap();
    near(f.point, [0., 0.5, -0.75]);
    near(f.normal, DVec3::new(0., 0.5, -1.).normalize());
    // A quarter of a cylinder's wall: the middle of the arc.
    let mut quarter = drum(1., 1., 64);
    let side = 0;
    let rest = quarter.solid.surface(Surface::new("rest", SurfaceKind::Curved));
    for t in 0..quarter.solid.triangles.len() {
        let p = quarter.solid.corners(t).iter().sum::<DVec3>() / 3.;
        if quarter.solid.owner[t] == side && !(p.x > 0. && p.z < 0.) {
            quarter.solid.owner[t] = rest;
        }
    }
    let f = on(&quarter, "side");
    let d = 0.5f64.sqrt();
    near(f.point, [d, 0., -d]);
    near(f.normal, [d, 0., -d]);
}

#[test]
fn snapping_works_in_six_directions_with_gap_offset_and_spin() {
    let base = cube([1., 2., 3.]);
    for (i, side) in SIX.iter().enumerate() {
        let to = on(&base, side);
        let opposite = SIX[i ^ 1];
        for face in [false, true] {
            let mut s = cube([0.2, 0.4, 0.6]);
            let m = snap(on(&s, opposite), to, 0.05, [0.1, -0.2], 0., face);
            // Shapes that already face each other never need a turn.
            assert_eq!(m.matrix3, DMat3::IDENTITY, "{side}");
            transform(&mut s, m);
            let f = on(&s, opposite);
            near(f.point, to.point + to.normal * 0.05 + to.u * 0.1 - to.v * 0.2);
            near(f.normal, -to.normal);
        }
        // Any other side has to be turned toward the target.
        for from in SIX {
            let mut s = cube([0.2, 0.4, 0.6]);
            let own = on(&s, from);
            let m = snap(own, to, 0., [0., 0.], 0., true);
            transform(&mut s, m);
            assert!((m.matrix3.determinant() - 1.).abs() < 1e-12);
            let landed = own.moved(m);
            near(landed.point, to.point);
            near(landed.normal, -to.normal);
            near(landed.v, to.v);
            let b = s.solid.bounds().unwrap();
            let low = b.min.dot(to.normal).min(b.max.dot(to.normal));
            assert!((low - to.point.dot(to.normal)).abs() < 1e-12, "{from} on {side} sinks in");
        }
        // Spin turns counter-clockwise as seen from outside: u goes to v.
        let m = snap(on(&base, opposite), to, 0., [0., 0.], 90., true);
        near(m.matrix3 * to.u, to.v);
        near(m.matrix3 * to.normal, to.normal);
    }
}

#[test]
fn snapping_onto_a_tilted_shape_follows_the_tilt() {
    let mut arm = cube([0.1, 1., 0.1]);
    transform(&mut arm, DAffine3::from_mat3(rotation(DVec3::X, 40.)));
    let to = on(&arm, "surface:top");
    let mut head = drum(0.2, 0.3, 24);
    let m = snap(on(&head, "bottom"), to, 0., [0., 0.], 0., true);
    transform(&mut head, m);
    near(on(&head, "surface:top").normal, to.normal);
    near(on(&head, "surface:top").point, to.point + to.normal * 0.3);
}

#[test]
fn marks_travel_and_mirrors_stay_right_handed() {
    let mut s = cube([1., 1., 1.]);
    s.marks.insert("hook".into(), Frame::new(DVec3::new(0.5, 0.2, 0.), DVec3::X));
    transform(&mut s, DAffine3::from_scale(DVec3::new(-2., 1., 1.)));
    assert!(s.solid.volume() > 0.);
    let f = on(&s, "hook");
    square(f);
    near(f.point, [-1., 0.2, 0.]);
    near(f.normal, -DVec3::X);
    near(f.v, DVec3::Y);
    // Stretching tilts a sloped mark's normal the way it tilts the slope.
    let slope = Frame::new(DVec3::ZERO, DVec3::new(1., 1., 0.));
    near(slope.moved(DAffine3::from_scale(DVec3::new(2., 1., 1.))).normal, DVec3::new(1., 2., 0.).normalize());
}

#[test]
fn points_and_normals_stand_alone_or_replace() {
    let free = Anchor { point: Some([1., 2., 3.]), ..Anchor::default() };
    let f = frame(&free, None).unwrap();
    assert_eq!((f.point, f.normal), (DVec3::new(1., 2., 3.), DVec3::Y));
    assert_eq!(f.stand().matrix3, DMat3::IDENTITY);
    let s = cube([1.; 3]);
    let f = frame(&Anchor { normal: Some([0., 0., -2.]), ..at("top") }, Some(&s)).unwrap();
    assert_eq!((f.point, f.normal), (DVec3::new(0., 0.5, 0.), -DVec3::Z));
}

#[test]
fn bad_anchors_explain_themselves() {
    let s = blind(0.);
    let fail = |a: Anchor, shape| {
        let e = frame(&a, shape).unwrap_err();
        assert!(!e.fix.is_empty(), "{e}");
        e
    };
    let e = fail(at("bor"), Some(&s));
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("unknown_anchor", "`bore`"));
    assert!(e.message.contains("`bore.side`"));
    assert_eq!(fail(at("tpo"), Some(&s)).fix, "`top`");
    assert_eq!(fail(at("top"), None).code, "anchor_shape");
    assert_eq!(fail(Anchor::default(), None).code, "anchor_missing");
    assert_eq!(fail(slid("top", [0.5, 1.5]), Some(&s)).code, "anchor_uv");
    let mut two = cube([1.; 3]);
    for (i, side) in [(4, "side.0"), (5, "side.1")] {
        two.solid.surfaces[i].name = side.into();
    }
    let e = fail(at("side"), Some(&two));
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("ambiguous_anchor", "`side.0`"));
}

#[test]
fn copies_line_up() {
    let line = copies(&Layout::Line { count: 3, step: [0.5, 0., 0.] }).unwrap();
    assert_eq!(line[0], DAffine3::IDENTITY);
    near(line[2].translation, [1., 0., 0.]);
    let ring = |count, angle| Layout::Ring { count, axis: Axis::Y, center: [1., 0., 0.], angle };
    let full = copies(&ring(4, 360.)).unwrap();
    assert_eq!(full[0], DAffine3::IDENTITY);
    near(full[1].transform_point3(DVec3::ZERO), [1., 0., 1.]);
    near(full[2].transform_point3(DVec3::ZERO), [2., 0., 0.]);
    let part = copies(&ring(3, 90.)).unwrap();
    near(part[2].transform_point3(DVec3::ZERO), [1., 0., 1.]);
    let grid = copies(&Layout::Grid { counts: [3, 1, 2], step: [1., 0., 2.], centered: true }).unwrap();
    assert_eq!(grid.len(), 6);
    near(grid.iter().map(|m| m.translation).sum(), DVec3::ZERO);
    let at = |x: f64, turn: f64| Place { move_by: [x, 0., 0.], rotate: [0., turn, 0.], ..Place::default() };
    let free = copies(&Layout::Places { places: vec![at(1., 0.), at(2., 90.)] }).unwrap();
    near(free[0].translation, [1., 0., 0.]);
    near(free[1].transform_point3(DVec3::X), [2., 0., -1.]);
    for bad in [
        Layout::Places { places: vec![] },
        Layout::Places { places: vec![Place { scale: [1., 0., 1.], ..at(0., 0.) }] },
        Layout::Line { count: 0, step: [1., 0., 0.] },
        Layout::Line { count: 2, step: [0.; 3] },
        Layout::Grid { counts: [100_000, 100_000, 1], step: [1.; 3], centered: false },
        ring(3, 400.),
        ring(3, 0.),
    ] {
        assert!(!copies(&bad).unwrap_err().fix.is_empty());
    }
}

#[test]
fn a_bend_is_smooth_and_keeps_volume_and_length() {
    let mut s = cube([0.2, 2., 0.1]);
    s.marks.insert("tip".into(), Frame::new(DVec3::new(0., 1., 0.), DVec3::Y));
    let volume = s.solid.volume();
    bend(&mut s, Axis::Y, 90., None, 0.).unwrap();
    assert!(s.solid.closure().is_closed());
    assert!((s.solid.volume() / volume - 1.).abs() < 0.002, "{}", s.solid.volume());
    // The bottom stays. The top now faces the front, a quarter circle away.
    let radius = 2. / (PI / 2.);
    near(on(&s, "surface:bottom").point, [0., -1., 0.]);
    let top = on(&s, "surface:top");
    near(top.normal, -DVec3::Z);
    near(top.point, [0., -1. + radius, -radius]);
    near(on(&s, "tip").point, top.point);
    near(on(&s, "tip").normal, top.normal);
    // Neighbouring facets of the outer wall never turn more than one step.
    let kind = |n: &str| s.solid.surfaces.iter().find(|x| x.name == n).unwrap().kind;
    assert_eq!((kind("back"), kind("left"), kind("top")), (SurfaceKind::Curved, SurfaceKind::Flat, SurfaceKind::Flat));
    let directed = s.solid.directed();
    for (&(a, b), &t) in &directed {
        let o = directed[&(b, a)];
        if s.solid.owner[t as usize] == s.solid.owner[o as usize] {
            let turn = s.solid.normal(t as usize).dot(s.solid.normal(o as usize));
            assert!(turn > 5.1f64.to_radians().cos(), "{turn}");
        }
    }
    // Otherwise the middle stays, and both ends turn by half.
    let mut post = cube([0.2, 2., 0.1]);
    bend(&mut post, Axis::Y, 90., None, 0.5).unwrap();
    let [low, high] = ["bottom", "top"].map(|n| on(&post, &format!("surface:{n}")));
    near(low.normal, [0., -0.5f64.sqrt(), -0.5f64.sqrt()]);
    near(low.point, [high.point.x, -high.point.y, high.point.z]);
    assert!(post.solid.points.iter().any(|p| p.distance(DVec3::new(0.1, 0., 0.05)) < 1e-9 || p.distance(DVec3::new(0.1, 0., -0.05)) < 1e-9));
    // Upward for a level beam, and the other way with a negative angle.
    for (angle, sign) in [(60., 1.), (-60., -1.)] {
        let mut beam = cube([2., 0.1, 0.1]);
        bend(&mut beam, Axis::X, angle, None, 0.).unwrap();
        near(on(&beam, "surface:right").normal, [0.5, sign * 0.75f64.sqrt(), 0.]);
    }
}

#[test]
fn a_bend_too_tight_or_along_itself_is_refused() {
    let mut s = cube([1., 1., 1.]);
    let e = bend(&mut s, Axis::Y, 180., None, 0.5).unwrap_err();
    assert_eq!(e.code, "bend_too_tight");
    // The suggested angle works.
    let angle: f64 = e.fix.split(' ').nth(2).unwrap().parse().unwrap();
    bend(&mut cube([1., 1., 1.]), Axis::Y, angle, None, 0.5).unwrap();
    assert_eq!(bend(&mut s, Axis::Y, 30., Some(DVec3::Y), 0.5).unwrap_err().code, "bend_direction");
    assert_eq!(bend(&mut s, Axis::Y, 400., None, 0.5).unwrap_err().code, "bend_range");
    assert_eq!(bend(&mut s, Axis::Y, f64::NAN, None, 0.5).unwrap_err().code, "bend_range");
}

#[test]
fn twist_and_taper_keep_the_low_end() {
    let mut s = cube([0.4, 2., 0.4]);
    let volume = s.solid.volume();
    twist(&mut s, Axis::Y, 90.).unwrap();
    assert!(s.solid.closure().is_closed());
    assert!((s.solid.volume() / volume - 1.).abs() < 0.003, "{}", s.solid.volume() / volume);
    let widest = |s: &Shape, y: f64| {
        s.solid.points.iter().filter(|p| (p.y - y).abs() < 1e-9).map(|p| p.x.abs().max(p.z.abs())).fold(0., f64::max)
    };
    assert!((widest(&s, -1.) - 0.2).abs() < 1e-9 && (widest(&s, 1.) - 0.2).abs() < 1e-9);
    assert!((widest(&s, 0.) - 0.2 * 2f64.sqrt()).abs() < 1e-3);

    let mut s = drum(1., 2., 32);
    s.marks.insert("rim".into(), Frame::new(DVec3::new(1., 0., 0.), DVec3::X));
    let before = s.solid.triangles.len();
    taper(&mut s, Axis::Y, 0.5).unwrap();
    // Straight walls need no extra triangles.
    assert_eq!(s.solid.triangles.len(), before);
    assert!((widest(&s, 1.) - 0.5).abs() < 1e-9 && (widest(&s, -1.) - 1.).abs() < 1e-9);
    near(on(&s, "rim").point, [0.75, 0., 0.]);
    near(on(&s, "rim").normal, DVec3::new(4., 1., 0.).normalize());
    let mut s = cube([1., 3., 1.]);
    taper(&mut s, Axis::Y, 0.).unwrap();
    assert!(s.solid.closure().is_closed() && (s.solid.volume() - 1.).abs() < 1e-9);
    assert_eq!(taper(&mut s, Axis::Y, -1.).unwrap_err().code, "taper_range");
}

#[test]
fn deforming_a_dense_round_shape_stays_closed() {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let mut s = ball(1.);
        twist(&mut s, axis, 300.).unwrap();
        taper(&mut s, axis, 0.3).unwrap();
        transform(&mut s, DAffine3::from_scale(DVec3::ONE + axis.vector() * 5.));
        bend(&mut s, axis, 120., None, 0.5).unwrap();
        assert!(s.solid.closure().is_closed() && s.solid.closure().degenerate == 0);
    }
}

#[test]
fn quarter_turns_are_exact() {
    assert_eq!(euler([0., 90., 0.]) * DVec3::X, -DVec3::Z);
    assert_eq!(euler([90., 0., 0.]) * DVec3::Y, DVec3::Z);
    // X first, then Y.
    assert_eq!(euler([90., 90., 0.]) * DVec3::Y, DVec3::X);
}

#[test]
fn copies_are_named_by_number() {
    let mut row = cube([1.; 3]);
    let first = row.solid.clone();
    for k in 1..3 {
        let mut next = first.clone();
        next.transform(DAffine3::from_translation(DVec3::X * 2. * f64::from(k)));
        row.solid.append(&next);
    }
    near(on(&row, "surface:right.0").point, [0.5, 0., 0.]);
    near(on(&row, "surface:right.2").point, [4.5, 0., 0.]);
    let e = frame(&at("surface:right"), Some(&row)).unwrap_err();
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("ambiguous_anchor", "`right.0`"));
    assert!(e.message.contains("`right.1` at [2.5, 0, 0]"), "{e}");
    let e = frame(&at("surface:right.7"), Some(&row)).unwrap_err();
    assert!(e.code == "unknown_anchor" && e.message.contains("3 copies") && e.fix == "`right.2`", "{e}");
}
#[test]
fn a_blind_hole_copied_keeps_its_wall_and_floor_together() {
    let mut two = blind(0.);
    let mut next = two.solid.clone();
    next.transform(DAffine3::from_translation(DVec3::X * 3.));
    two.solid.append(&next);
    // Each opening, not the middle of both.
    near(on(&two, "bore.0").point, [0., 0.5, 0.]);
    near(on(&two, "bore.1").point, [3., 0.5, 0.]);
}
/// The top of a block leans by this many degrees toward the front.
fn ramp(degrees: f64) -> Shape {
    let mut s = cube([4., 1., 4.]);
    let rise = 4. * degrees.to_radians().tan();
    s.solid.points.iter_mut().filter(|p| p.y > 0. && p.z > 0.).for_each(|p| p.y += rise);
    s
}
#[test]
fn a_tilted_piece_lies_flat_on_a_slope() {
    let (base, post) = (ramp(30.), cube([0.2, 1., 0.4]));
    for (offset, spin) in [([0., 0.], 0.), ([0.7, -0.5], 0.), ([0., 0.3], 35.)] {
        let (from, to) = (on(&post, "bottom"), on(&base, "top"));
        let m = snap(from, to, 0., offset, spin, false);
        let (m, stand) = tilt(m, m.transform_point3(from.point), to, &base.solid, 0.).unwrap();
        near(stand.normal, [0., 30f64.to_radians().cos(), -(30f64.to_radians().sin())]);
        let mut s = post.clone();
        transform(&mut s, m);
        // All four corners of its foot lie on the slope.
        let up: Vec<f64> = s.solid.points.iter().map(|p| (*p - stand.point).dot(stand.normal)).collect();
        assert_eq!(up.iter().filter(|h| h.abs() < 1e-9).count(), 4, "{up:?}");
        assert!(up.iter().all(|h| *h > -1e-9 && *h < 1. + 1e-9), "{up:?}");
        assert!(travel(&s.solid, &base.solid, stand.normal).unwrap().abs() < 1e-9);
    }
}
#[test]
fn tilt_changes_nothing_on_a_level_top_and_refuses_to_miss() {
    let (base, post) = (cube([4., 1., 4.]), cube([0.2, 1., 0.4]));
    let (from, to) = (on(&post, "bottom"), on(&base, "top"));
    let go = |offset: [f64; 2]| {
        let m = snap(from, to, 0.1, offset, 20., false);
        (m, tilt(m, m.transform_point3(from.point), to, &base.solid, 0.1))
    };
    let (plain, tilted) = go([1., 0.5]);
    assert_eq!(tilted.unwrap().0, plain);
    assert_eq!(go([9., 0.]).1.unwrap_err().code, "tilt_misses");
}
#[test]
fn a_piece_on_a_ridge_stays_upright() {
    let mut roof = cube([2., 1., 2.]);
    roof.solid.points.iter_mut().filter(|p| p.y > 0.).for_each(|p| p.x *= 1e-9);
    let (point, normal) = ground(&roof.solid, DVec3::new(0., 3., 0.2), DVec3::Y).unwrap();
    near(point, [0., 0.5, 0.2]);
    near(normal, DVec3::Y);
}
