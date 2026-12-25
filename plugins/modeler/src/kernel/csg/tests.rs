use super::*;
use crate::kernel::edges;
use std::f64::consts::TAU;

/// A box between two corners with six named sides.
pub fn cuboid(min: [f64; 3], max: [f64; 3]) -> Solid {
    let mut s = Solid::default();
    for i in 0..8 {
        let pick = |k: usize| if i >> k & 1 == 1 { max[k] } else { min[k] };
        s.point(DVec3::new(pick(0), pick(1), pick(2)));
    }
    for (name, f) in [
        ("left", [0, 4, 6, 2]),
        ("right", [1, 3, 7, 5]),
        ("bottom", [0, 1, 5, 4]),
        ("top", [2, 6, 7, 3]),
        ("front", [0, 2, 3, 1]),
        ("back", [4, 5, 7, 6]),
    ] {
        let o = s.surface(Surface::new(name, SurfaceKind::Flat));
        s.fan(&f, o);
    }
    assert!(s.closure().is_closed() && s.volume() > 0.);
    s
}
/// Along Y, from `low` to `high`.
pub fn cylinder(radius: f64, low: f64, high: f64, n: u32) -> Solid {
    let mut s = Solid::default();
    let side = s.surface(Surface::new("side", SurfaceKind::Curved));
    let top = s.surface(Surface::new("top", SurfaceKind::Flat));
    let bottom = s.surface(Surface::new("bottom", SurfaceKind::Flat));
    for y in [low, high] {
        for i in 0..n {
            let a = f64::from(i) * TAU / f64::from(n);
            s.point(DVec3::new(radius * libm::cos(a), y, -radius * libm::sin(a)));
        }
    }
    for i in 0..n {
        let j = (i + 1) % n;
        s.fan(&[i, j, j + n, i + n], side);
    }
    let ring: Vec<u32> = (0..n).collect();
    s.fan(&ring.iter().map(|i| i + n).collect::<Vec<_>>(), top);
    s.fan(&ring.iter().rev().copied().collect::<Vec<_>>(), bottom);
    assert!(s.closure().is_closed() && s.volume() > 0.);
    s
}
pub fn at(mut s: Solid, x: f64, y: f64, z: f64) -> Solid {
    s.transform(DAffine3::from_translation(DVec3::new(x, y, z)));
    s
}
fn names(s: &Solid) -> Vec<&str> {
    let mut n: Vec<&str> = s.surfaces.iter().map(|s| s.name.as_str()).collect();
    n.sort_unstable();
    n
}
/// Closed, no slivers that could be avoided, no point that only divides a line.
pub fn sound(s: &Solid) {
    let c = s.closure();
    assert!(c.is_closed(), "{c:?}");
    assert_eq!(c.degenerate, 0);
    assert!(s.volume() > 0.);
    s.validate().unwrap();
}
fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1e-3), "{a} is not {b}");
}

#[test]
fn a_hole_keeps_every_name_and_leaves_a_clean_ring() {
    let block = cuboid([-1., 0., -1.], [1., 1., 1.]);
    let drill = cylinder(0.5, -1., 2., 24);
    let s = cut(&block, &[&drill], Some("bore")).unwrap();
    sound(&s);
    let ring = 24. / 2. * 0.25 * (TAU / 24.).sin();
    close(s.volume(), 4. - ring);
    assert_eq!(names(&s), ["back", "bore.side", "bottom", "front", "left", "right", "top"]);
    // Eight corners and two rings, and nothing between them.
    assert_eq!(s.points.len(), 8 + 48);
    let all = edges::chains(&s);
    let rings: Vec<_> = all.iter().filter(|c| c.closed).collect();
    assert_eq!((all.len(), rings.len()), (14, 2));
    assert!(rings.iter().all(|c| c.edges.len() == 24 && c.convex));
}
#[test]
fn flush_boxes_join_without_a_seam() {
    let a = cuboid([0., 0., 0.], [1., 1., 1.]);
    let b = cuboid([1., 0., 0.], [3., 1., 1.]);
    let s = union(&[&a, &b]).unwrap();
    sound(&s);
    assert_eq!((s.points.len(), s.triangles.len()), (8, 12));
    close(s.volume(), 3.);
    assert_eq!(edges::chains(&s).len(), 12);
}
#[test]
fn flush_shapes_turned_as_a_group_still_join_cleanly() {
    // Turning leaves every flush face wrong in its last digit.
    let turn = DAffine3::from_axis_angle(DVec3::new(1., 2., 3.).normalize(), 0.7);
    let parts = [cuboid([0.; 3], [1., 0.2, 1.]), cuboid([0.2, 0.2, 0.], [0.8, 1., 1.]), at(cylinder(0.25, 0., 0.3, 32), 0.5, 1., 0.5)];
    let upright = union(&parts.iter().collect::<Vec<_>>()).unwrap();
    let turned: Vec<Solid> = parts.iter().map(|p| { let mut p = p.clone(); p.transform(turn); p }).collect();
    let s = union(&turned.iter().collect::<Vec<_>>()).unwrap();
    sound(&s);
    close(s.volume(), upright.volume());
    assert_eq!((s.points.len(), s.triangles.len()), (upright.points.len(), upright.triangles.len()));
    assert_eq!(edges::chains(&s).len(), edges::chains(&upright).len());
}
#[test]
fn a_flush_label_of_another_name_keeps_its_outline() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    let mut b = cuboid([1., 0., 0.], [2., 1., 1.]);
    b.surfaces.iter_mut().for_each(|s| s.name = format!("lid.{}", s.name));
    let s = union(&[&a, &b]).unwrap();
    sound(&s);
    assert_eq!((s.points.len(), s.surfaces.len()), (12, 10));
}
#[test]
fn a_cutter_that_ends_on_a_surface_leaves_no_skin() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    let through = cut(&a, &[&at(cylinder(0.2, 0., 1., 16), 0.5, 0., 0.5)], Some("bore")).unwrap();
    sound(&through);
    assert_eq!((through.points.len(), names(&through).contains(&"bore.top")), (8 + 32, false));
    // The same end reached by arithmetic that rounds.
    let end = 0.1 + 0.2;
    let b = cuboid([0.; 3], [1., 0.3, 1.]);
    let s = cut(&b, &[&cuboid([0.2, 0.1, 0.2], [0.8, end, 0.8])], Some("slot")).unwrap();
    sound(&s);
    assert_eq!((s.points.len(), names(&s).contains(&"slot.bottom"), names(&s).contains(&"slot.top")), (16, true, false));
}
#[test]
fn repeating_a_cut_changes_nothing() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    for tool in [at(cylinder(0.3, -1., 2., 24), 0.5, 0., 0.5), at(cylinder(0.3, 0.5, 2., 24), 1., 0., 1.), cuboid([0.5, 0.5, -1.], [2., 2., 0.5])] {
        let once = cut(&a, &[&tool], Some("bore")).unwrap();
        let twice = cut(&once, &[&tool], Some("bore")).unwrap();
        sound(&twice);
        close(once.volume(), twice.volume());
        assert_eq!((once.points.len(), once.triangles.len()), (twice.points.len(), twice.triangles.len()));
        assert_eq!(names(&once), names(&twice));
        // Twice in one list as well.
        assert_eq!(cut(&a, &[&tool, &tool], Some("bore")).unwrap().triangles.len(), once.triangles.len());
    }
}
#[test]
fn misses_say_how_far_and_between_what() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    let far = at(cylinder(0.1, 0., 0.5, 16), 0.5, 1.012, 0.5);
    let e = cut(&a, &[&cylinder(0.1, -1., 2., 16), &far], Some("bore")).unwrap_err();
    assert_eq!(e.code, "cut_missed");
    for part in ["Tool 2 of 2", "misses the solid by 12 mm", "its `bottom`", "the solid's `top`"] {
        assert!(e.message.contains(part), "{e}");
    }
    assert!(e.fix.contains("[0, -0.112, 0]"), "{e}");
    let moved = at(far, 0., -0.112, 0.);
    assert!(cut(&a, &[&moved], None).is_ok());
    assert!(cut(&a, &[&at(moved, 0., 9., 0.)], Some("bore")).unwrap_err().message.contains(" of the cut `bore` misses"));
    let e = cut(&a, &[&cuboid([0.2, 1., 0.2], [0.8, 2., 0.8])], None).unwrap_err();
    assert!(e.code == "cut_missed" && e.message.contains("only touches") && e.message.contains("`bottom` lies on `top`"), "{e}");
    let e = intersect(&[&a, &at(a.clone(), 3., 0., 0.)]).unwrap_err();
    assert!(e.code == "intersect_empty" && e.message.contains("2 m apart, between `right` and `left`"), "{e}");
    let e = cut(&a, &[&cuboid([-1.; 3], [2.; 3])], None).unwrap_err();
    assert_eq!(e.code, "cut_removed_everything");
    assert_eq!(cut(&a, &[&a], None).unwrap_err().code, "cut_removed_everything");
}
#[test]
fn inside_out_and_open_input_are_noticed() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    let mut inside_out = cylinder(0.2, -1., 2., 16);
    inside_out.turn();
    let mut both = at(a.clone(), 3., 0., 0.);
    both.turn();
    let mut mixed = a.clone();
    mixed.append(&both);
    let hole = cut(&a, &[&at(inside_out, 0.5, 0., 0.5)], None).unwrap();
    sound(&hole);
    assert!(hole.volume() < 0.9);
    close(union(&[&mixed]).unwrap().volume(), 2.);
    let mut open = a.clone();
    open.retain(|t, _| t != 0);
    let e = union(&[&a, &open]).unwrap_err();
    assert!(e.code == "open_input" && e.message.contains("Item 2") && e.message.contains("3 edges"), "{e}");
    assert_eq!(union(&[]).unwrap_err().code, "empty_input");
    assert_eq!(cut(&a, &[&Solid::default()], None).unwrap_err().code, "empty_input");
}
#[test]
fn a_solid_that_overlaps_itself_is_resolved() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    // Overlapping, flush, equal, and crossing in the middle.
    for (other, volume) in [
        (cuboid([0.5, 0.5, 0.5], [1.5; 3]), 2. - 0.125),
        (cuboid([1., 0., 0.], [2., 1., 1.]), 2.),
        (a.clone(), 1.),
        (cuboid([0.25, -1., 0.25], [0.75, 2., 0.75]), 1.5),
        (cuboid([2.; 3], [3.; 3]), 2.),
    ] {
        let mut both = a.clone();
        both.append(&other);
        let s = union(&[&both]).unwrap();
        sound(&s);
        close(s.volume(), volume);
    }
}
#[test]
fn contact_along_an_edge_or_a_point_stays_closed() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    for min in [[1., 1., 0.], [1., 1., 1.]] {
        let b = cuboid(min, min.map(|x| x + 1.));
        let s = union(&[&a, &b]).unwrap();
        sound(&s);
        close(s.volume(), 2.);
        assert_eq!(overlap(&a, &b).unwrap(), 0.);
        // Two opposite quarters removed leave blocks that meet on a line.
        let c = cuboid([0.; 3], [2., 2., 1.]);
        let s = cut(&c, &[&cuboid([0., 0., -1.], [1., 1., 2.]), &cuboid([1., 1., -1.], [2., 2., 2.])], None).unwrap();
        sound(&s);
        close(s.volume(), 2.);
    }
}
#[test]
fn thin_walls_survive() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    for wall in [1e-3, 1e-5, 2e-6] {
        let s = cut(&a, &[&cuboid([wall, wall, wall], [1. - wall, 2., 1. - wall])], None).unwrap();
        sound(&s);
        assert_eq!(s.points.len(), 16);
        let inner = (1. - 2. * wall) * (1. - 2. * wall) * (1. - wall);
        assert!((s.volume() - (1. - inner)).abs() < 1e-9, "{wall}");
    }
}
#[test]
fn many_cutters_give_one_result_on_any_number_of_threads() {
    let plate = cuboid([0.; 3], [2., 0.1, 2.]);
    let mut tools: Vec<Solid> =
        (0..100).map(|i| at(cylinder(0.06, -1., 1., 16), 0.1 + f64::from(i % 10) * 0.2, 0., 0.1 + f64::from(i / 10) * 0.2)).collect();
    tools.extend((0..9).map(|i| cuboid([0.15 + 0.2 * f64::from(i), 0.05, 0.05], [0.2 + 0.2 * f64::from(i), 1., 1.95])));
    let tools: Vec<&Solid> = tools.iter().collect();
    let run = |threads| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| (cut(&plate, &tools, Some("hole")).unwrap(), union(&tools).unwrap()))
    };
    let one = run(1);
    sound(&one.0);
    let bits = |s: &Solid| s.points.iter().flat_map(|p| p.to_array()).map(f64::to_bits).collect::<Vec<_>>();
    for threads in [2, 7, 12, 12] {
        let other = run(threads);
        assert!(one == other && bits(&one.0) == bits(&other.0) && bits(&one.1) == bits(&other.1));
    }
}
#[test]
fn volumes_add_up_for_turned_shapes() {
    let a = cylinder(0.5, -0.4, 0.7, 20);
    for i in 1..25 {
        let mut b = cuboid([-0.3, -0.2, -0.6], [0.4, 0.5, 0.3]);
        b.transform(DAffine3::from_axis_angle(DVec3::new(f64::from(i), 2., -1.).normalize(), f64::from(i) * 0.37));
        let both = overlap(&a, &b).unwrap();
        let (u, c, x) = (union(&[&a, &b]).unwrap(), cut(&a, &[&b], None).unwrap(), intersect(&[&a, &b]).unwrap());
        [&u, &c, &x].into_iter().for_each(sound);
        close(u.volume(), a.volume() + b.volume() - both);
        close(c.volume(), a.volume() - both);
        close(x.volume(), both);
    }
}
#[test]
fn a_slice_keeps_the_side_its_normal_points_to() {
    let a = cylinder(0.5, 0., 1., 24);
    let top = slice(&a, DVec3::Y * 0.25, DVec3::Y * 3., None).unwrap();
    sound(&top);
    close(top.volume(), a.volume() * 0.75);
    assert_eq!((names(&top), top.points.len()), (vec!["cut", "side", "top"], 48));
    let tilted = slice(&a, DVec3::Y * 0.5, DVec3::new(1., -2., 0.5), Some("face")).unwrap();
    sound(&tilted);
    close(tilted.volume(), a.volume() * 0.5);
    let e = slice(&a, DVec3::Y * 1.5, DVec3::Y, None).unwrap_err();
    assert!(e.code == "slice_missed" && e.message.contains("behind the plane, 500 mm away") && e.fix.contains("[0, 0.5, 0]"), "{e}");
    assert_eq!(slice(&a, DVec3::ZERO, DVec3::ZERO, None).unwrap_err().code, "slice_normal");
}
#[test]
fn a_hull_names_what_it_kept_and_what_it_bridged() {
    let a = cylinder(0.5, 0., 1., 24);
    let s = hull(&[&a, &at(a.clone(), 3., 0., 0.)]).unwrap();
    sound(&s);
    close(s.volume(), a.volume() + 3. * a.bounds().unwrap().size().z);
    assert_eq!(names(&s), ["bottom", "hull.0", "hull.1", "side", "side", "top"]);
    assert_eq!(s.points.len(), 52);
    let same = hull(&[&a]).unwrap();
    close(same.volume(), a.volume());
    assert_eq!(names(&same), ["bottom", "side", "top"]);
}
#[test]
fn a_closed_cavity_is_kept_when_the_solid_is_used_again() {
    let a = cuboid([0.; 3], [1., 1., 1.]);
    let hollow = cut(&a, &[&cuboid([0.2; 3], [0.8; 3])], Some("void")).unwrap();
    sound(&hollow);
    close(hollow.volume(), 1. - 0.216);
    close(union(&[&hollow]).unwrap().volume(), hollow.volume());
    let mut turned = hollow.clone();
    turned.turn();
    close(union(&[&turned]).unwrap().volume(), hollow.volume());
    let drilled = cut(&hollow, &[&at(cylinder(0.1, 0.5, 2., 16), 0.5, 0., 0.5)], None).unwrap();
    sound(&drilled);
    assert_eq!(drilled.shells().len(), 1);
}
/// Two triangles of a flat square lie on each other next to its edge.
fn folded(far: DVec3) -> (Vec<DVec3>, Vec<[u32; 3]>) {
    // A roof with two tips, whose base is folded back along its first edge.
    let points = vec![DVec3::ZERO, DVec3::X, DVec3::new(0.2, 1., 0.), far, DVec3::new(0.3, 0.6, 1.), DVec3::new(0.7, 0.4, 1.)];
    (points, vec![[1, 0, 2], [0, 1, 3], [1, 2, 4], [2, 0, 4], [0, 3, 5], [3, 1, 5], [1, 4, 5], [4, 0, 5]])
}
#[test]
fn folds_cancel_without_changing_the_volume() {
    // The far corner inside the other triangle, then beyond either of its sides.
    for far in [DVec3::new(0.4, 0.3, 0.), DVec3::new(0.9, 0.8, 0.), DVec3::new(-0.4, 0.8, 0.)] {
        let (mut points, mut triangles) = folded(far);
        let mut owner = vec![0; triangles.len()];
        let solid = |p: &[DVec3], t: &[[u32; 3]]| Solid {
            points: p.to_vec(),
            triangles: t.to_vec(),
            owner: vec![0; t.len()],
            surfaces: vec![Surface::new("skin", SurfaceKind::Free)],
        };
        let before = solid(&points, &triangles);
        assert!(before.closure().is_closed() && clean::folds(&before) > 0);
        unfold::unfold(&mut points, &mut triangles, &mut owner, 1e-9);
        let after = solid(&points, &triangles);
        assert!(after.closure().is_closed(), "{:?}", after.closure());
        close(after.volume(), before.volume());
        assert!(clean::folds(&after) < clean::folds(&before) && owner.len() == triangles.len());
    }
}
#[test]
fn a_corner_on_a_long_side_leaves_no_flat_triangle() {
    let mut points = vec![DVec3::ZERO, DVec3::X, DVec3::new(0.4, 0., 0.), DVec3::new(0.5, -1., 0.), DVec3::new(0.5, 0., 1.)];
    let mut triangles = vec![[0, 1, 2], [1, 0, 3], [2, 1, 4], [0, 2, 4], [1, 3, 4], [3, 0, 4]];
    let mut owner = vec![0; 6];
    mesh::absorb(&mut points, &mut triangles, &mut owner, 1e-9, false);
    let s = Solid { points, triangles, owner, surfaces: vec![Surface::new("skin", SurfaceKind::Free)] };
    assert!(s.closure().is_closed());
    assert!((0..6).all(|t| s.cross(t).length() > 0.1));
}
#[test]
fn many_flat_triangles_go_quickly() {
    // Many pieces in one solid, each with a corner on a long side. Reading the
    // whole mesh for each of them would take the better part of a minute.
    let n = 20_000;
    let one = [DVec3::ZERO, DVec3::X, DVec3::new(0.4, 0., 0.), DVec3::new(0.5, -1., 0.), DVec3::new(0.5, 0., 1.)];
    let faces = [[0, 1, 2], [1, 0, 3], [2, 1, 4], [0, 2, 4], [1, 3, 4], [3, 0, 4]];
    let mut points: Vec<DVec3> = (0..n).flat_map(|i| one.map(|p| p + DVec3::X * f64::from(i) * 2.)).collect();
    let mut triangles: Vec<[u32; 3]> = (0..n as u32).flat_map(|i| faces.map(|t| t.map(|c| c + i * 5))).collect();
    let mut owner = vec![0; triangles.len()];
    let start = std::time::Instant::now();
    mesh::absorb(&mut points, &mut triangles, &mut owner, 1e-9, false);
    assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    let s = Solid { points, triangles, owner, surfaces: vec![Surface::new("skin", SurfaceKind::Free)] };
    assert!(s.closure().is_closed() && s.closure().degenerate == 0, "{:?}", s.closure());
}
