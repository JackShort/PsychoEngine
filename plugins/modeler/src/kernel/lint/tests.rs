use super::*;
use crate::kernel::{
    check::fixtures::{block, pipe, rod},
    solid::Solid,
};
use glam::{DAffine3, DQuat, DVec2, DVec3};
use std::sync::Arc;

fn put(solid: Solid, place: DAffine3) -> Placed {
    Placed { shape: Arc::new(Shape::new(&solid)), place }
}
fn at(x: f64, y: f64, z: f64) -> DAffine3 {
    DAffine3::from_translation(DVec3::new(x, y, z))
}
fn deep(a: &Placed, b: &Placed) -> Option<f64> {
    let (one, two) = (cross(a, b, 1e-5), cross(b, a, 1e-5));
    assert_eq!(one.is_some(), two.is_some());
    if let (Some(one), Some(two)) = (one, two) {
        assert!((one.depth - two.depth).abs() < 1e-6, "{one:?} is not {two:?}");
    }
    one.map(|c| c.depth)
}
/// Without the triangles that look straight down.
fn hollow(mut s: Solid) -> Solid {
    let down: Vec<bool> = (0..s.triangles.len()).map(|t| s.normal(t).y < -0.99).collect();
    s.retain(|t, _| !down[t]);
    s
}

#[test]
fn depth_does_not_depend_on_where_two_things_stand() {
    let turn = DAffine3::from_rotation_translation(DQuat::from_euler(glam::EulerRot::XYZ, 0.3, 1.1, -0.4), DVec3::new(40., 3., -70.));
    let table = put(block([1., 0.8, 1.], [0., 0.4, 0.]), turn);
    for sunk in [0.003, 0.05] {
        let cup = put(rod(0.04, 0.1, 48, [0., 0.05, 0.]), turn * at(0.1, 0.8 - sunk, 0.2));
        let got = deep(&table, &cup).unwrap();
        assert!((got - sunk).abs() < 1e-4, "{got} is not {sunk}");
    }
    assert_eq!(deep(&table, &put(rod(0.04, 0.1, 48, [0., 0.05, 0.]), turn * at(0.1, 0.8, 0.2))), None);
}
#[test]
fn a_heap_of_shells_hides_nothing() {
    // The nearest surface to the pin's tip is the second block's side, which
    // lies in the first one.
    let mut heap = block([1., 1., 1.], [0.; 3]);
    heap.append(&block([0.2, 1.4, 0.2], [0.16, 0., 0.]));
    let pin = put(block([0.02, 1., 0.02], [0., 0.8, 0.]), DAffine3::IDENTITY);
    let got = deep(&put(heap, DAffine3::IDENTITY), &pin).unwrap();
    assert!((got - 0.2).abs() < 1e-6, "{got}");
}
#[test]
fn a_missing_underside_still_has_an_inside_and_an_open_box_does_not() {
    let house = hollow(block([2., 2., 2.], [0., 1., 0.]));
    assert!(Shape::new(&house).solid());
    let mut bin = house.clone();
    bin.transform(DAffine3::from_rotation_x(std::f64::consts::PI));
    assert!(!Shape::new(&bin).solid());
    let ball = put(block([0.2; 3], [0., 0.5, 0.]), DAffine3::IDENTITY);
    assert!((deep(&put(house, DAffine3::IDENTITY), &ball).unwrap() - 0.5).abs() < 0.11);
    assert_eq!(deep(&put(bin, at(0., 2., 0.)), &ball), None);
}
#[test]
fn a_hollow_stays_hollow() {
    // A safe with a coin in it, and the same with its faces inside out.
    let mut safe = block([1., 1., 1.], [0.; 3]);
    let mut room = block([0.8, 0.8, 0.8], [0.; 3]);
    room.turn();
    safe.append(&room);
    let coin = put(block([0.1; 3], [0.; 3]), DAffine3::IDENTITY);
    let whole = Shape::new(&safe);
    assert!((whole.volume() - (1. - 0.512)).abs() < 1e-9 && whole.shells.len() == 1);
    assert_eq!(deep(&put(safe, DAffine3::IDENTITY), &coin), None);
    let mut wrong = block([1., 1., 1.], [0.; 3]);
    wrong.turn();
    assert!((Shape::new(&wrong).volume() - 1.).abs() < 1e-9);
    // Through a pipe and not into its wall.
    let pipe = put(pipe(0.1, 0.08, 1., 48, [0.; 3]), DAffine3::IDENTITY);
    assert_eq!(deep(&pipe, &put(rod(0.05, 2., 24, [0.; 3]), DAffine3::IDENTITY)), None);
}
#[test]
fn a_sheet_has_no_inside_but_goes_into_things() {
    let mut leaf = Solid::default();
    let s = leaf.surface(crate::kernel::Surface::new("leaf", crate::kernel::SurfaceKind::Flat));
    let corners = [[-0.5, 0., 0.], [0.5, 0., 0.], [0., 1., 0.]].map(|p| leaf.point(DVec3::from(p)));
    leaf.triangle(corners, s);
    let leaf = put(leaf, at(0., 0.9, 0.));
    let found = cross(&put(block([4., 2., 4.], [0.; 3]), DAffine3::IDENTITY), &leaf, 1e-5).unwrap();
    assert!(found.sheet && (found.depth - 0.1).abs() < 1e-6, "{found:?}");
}
#[test]
fn near_boxes_are_found_once_each() {
    let boxes: Vec<_> = [0., 0.9, 5., 5.5, 1.05].iter().map(|&x| put(block([1.; 3], [0.; 3]), at(x, 0., 0.)).bounds()).chain([None]).collect();
    assert_eq!(close(&boxes, 0.), [[0, 1], [1, 4], [2, 3]]);
    assert_eq!(close(&boxes, 0.1), [[0, 1], [0, 4], [1, 4], [2, 3]]);
}
#[test]
fn only_faces_that_look_the_same_way_in_one_plane_flicker() {
    let board = put(block([2., 0.1, 1.], [0.; 3]), DAffine3::from_rotation_translation(DQuat::from_rotation_y(0.7), DVec3::new(9., 1., -4.)));
    let beside = |x: f64, y: f64| Placed { place: board.place * at(x, y, 0.), ..put(block([1., 0.1, 0.4], [0.; 3]), DAffine3::IDENTITY) };
    let flush = |x: f64, y: f64| flicker(&board, &beside(x, y), PAIRS).unwrap();
    // Above and below are two planes.
    let found = flush(0.2, 0.);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|f| (f.area - 0.4).abs() < 1e-6 && f.normal.y.abs() > 0.999), "{found:?}");
    assert!(flush(1., 0.).iter().all(|f| (f.area - 0.2).abs() < 1e-6));
    // Lying on it, a millimetre higher, and side by side.
    for (x, y) in [(0.2, 0.1), (0.2, 0.001), (1.5, 0.)] {
        assert!(flush(x, y).iter().all(|f| f.area < 1e-6));
    }
}
#[test]
fn a_thing_is_swallowed_only_as_a_whole() {
    let house = put(block([4.; 3], [0.; 3]), DAffine3::IDENTITY);
    let ball = |x: f64| put(block([0.2; 3], [0.; 3]), at(x, 0., 0.));
    assert!(swallowed(&ball(1.8), &house) && !swallowed(&house, &ball(1.8)));
    assert!(!swallowed(&ball(1.95), &house) && !swallowed(&ball(9.), &house));
}
#[test]
fn what_nothing_carries_floats() {
    let ground = |x: f64, _: f64| Some(if x > 50. { 10. } else { 0. });
    let table = put(block([1., 0.8, 1.], [0., 0.4, 0.]), DAffine3::IDENTITY);
    let cup = |y: f64| put(rod(0.04, 0.1, 24, [0., 0.05, 0.]), at(0.1, y, 0.));
    assert_eq!(stand(&[&table], &[], &ground), Stand::Held);
    assert_eq!(stand(&[&cup(0.8)], &[&table], &ground), Stand::Held);
    let by = |s: Stand| match s {
        Stand::Floats { by, .. } => by.unwrap(),
        s => panic!("{s:?} does not float"),
    };
    assert!((by(stand(&[&cup(0.83)], &[&table], &ground)) - 0.03).abs() < 1e-6);
    // The cup beside the table is as high above the ground.
    assert!((by(stand(&[&cup(0.83)], &[], &ground)) - 0.83).abs() < 1e-6);
    // A lamp hangs from the board above it.
    let shelf = put(block([1., 0.1, 1.], [0., 0.05, 0.]), at(0., 0.93, 0.));
    assert_eq!(stand(&[&cup(0.83)], &[&table, &shelf], &ground), Stand::Held);
    assert!(matches!(stand(&[&cup(0.83)], &[], &|_, _| None), Stand::Floats { by: None, .. }));
}
#[test]
fn a_fence_post_stands_in_the_ground_and_a_lost_crate_lies_under_it() {
    let ground = |_: f64, _: f64| Some(0.);
    let post = |y: f64| put(block([0.1, 1., 0.1], [0., 0.5, 0.]), at(0., y, 0.));
    assert_eq!(stand(&[&post(-0.6)], &[], &ground), Stand::Held);
    let Stand::Buried { share, .. } = stand(&[&post(-0.95)], &[], &ground) else { panic!("it shows 5 cm") };
    assert!((share - 0.95).abs() < 1e-6);
    assert!(matches!(stand(&[&post(-3.)], &[], &ground), Stand::Buried { share: 1., .. }));
}

/// A ball of `n` by `2 n` patches.
fn ball(n: usize) -> Solid {
    let mut out = Solid::default();
    let s = out.surface(crate::kernel::solid::Surface::new("skin", crate::kernel::solid::SurfaceKind::Free));
    let at = |i: usize, j: usize| {
        let (u, v) = (std::f64::consts::PI * i as f64 / n as f64, std::f64::consts::PI * (j % (2 * n)) as f64 / n as f64);
        DVec3::new(u.sin() * v.cos(), u.cos(), u.sin() * v.sin()) * 0.5
    };
    for i in 0..=n {
        for j in 0..2 * n {
            out.point(at(i, j));
        }
    }
    let id = |i: usize, j: usize| (i * 2 * n + j % (2 * n)) as u32;
    for i in 0..n {
        for j in 0..2 * n {
            out.triangle([id(i, j), id(i + 1, j + 1), id(i + 1, j)], s);
            out.triangle([id(i, j), id(i, j + 1), id(i + 1, j + 1)], s);
        }
    }
    out
}
#[test]
fn two_dense_things_in_one_place_are_weighed_and_not_walked_to_the_end() {
    let place = DAffine3::from_rotation_translation(DQuat::from_rotation_z(0.01), DVec3::new(1e-3, 0., 0.));
    let [coarse, fine] = [20, 200].map(|n| put(ball(n), DAffine3::IDENTITY));
    let other = |p: &Placed| Placed { place, ..p.clone() };
    let whole = weigh(&coarse, &other(&coarse), 1e-3, usize::MAX - 1);
    assert!((1_600..100_000).contains(&whole), "{whole}");
    // Stopped at the limit, however much there is.
    for most in [1_000, 50_000] {
        assert_eq!(weigh(&fine, &other(&fine), 1e-3, most), most + 1);
    }
    assert_eq!(flicker(&fine, &other(&fine), 1_000), Err(TooMany));
    assert_eq!(weigh(&fine, &Placed { place: at(3., 0., 0.), ..fine.clone() }, 1e-3, 10), 0);
}
#[test]
fn a_shell_keeps_only_its_own_surfaces() {
    // Each brick has six of them. Kept for every brick they would be 60 000.
    let mut wall = Solid::default();
    (0..100).for_each(|i| wall.append(&block([0.1; 3], [f64::from(i) * 0.2, 0., 0.])));
    let shape = Shape::new(&wall);
    assert_eq!((shape.shells.len(), wall.surfaces.len()), (100, 600));
    let one = super::shape::part(&wall, &[0, 1, 2]);
    assert!(one.surfaces.len() <= 3 && one.owner.iter().all(|&o| (o as usize) < one.surfaces.len()));
}

#[test]
fn a_picture_that_is_pulled_is_measured_in_both_directions() {
    let at = [DVec3::ZERO, DVec3::new(2., 0., 0.), DVec3::new(0., 0., -1.)];
    let on = |u: f64, v: f64| grain(at, [DVec2::ZERO, DVec2::new(u, 0.), DVec2::new(0., v)], [512.; 2]).unwrap();
    // Two metres on a whole picture, one on half of it: 256 texels a metre.
    let even = on(1., 0.5);
    assert!((even.texels - 256.).abs() < 1e-6 && (even.pulled - 1.).abs() < 1e-9 && (even.area - 1.).abs() < 1e-12, "{even:?}");
    let long = on(1., 0.05);
    assert!((long.pulled - 10.).abs() < 1e-6 && long.span > 500., "{long:?}");
    assert!(on(1., 0.).pulled.is_infinite());
    assert!(grain([DVec3::ZERO; 3], [DVec2::ZERO; 3], [512.; 2]).is_none());
}
