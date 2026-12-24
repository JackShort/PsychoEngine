//! Distances, rays and the box tree.
use super::{
    body::*,
    fixtures::{block, rod},
    tri::{self, Tri},
};
use crate::kernel::solid::Bounds;
use glam::{DAffine3, DVec3};

#[test]
fn signed_distance_is_right_at_faces_edges_and_corners() {
    let b = Body::new(&block([2., 2., 2.], [0.; 3]));
    assert!(b.closed);
    for (p, want) in [
        (DVec3::ZERO, -1.),
        (DVec3::new(0.9, 0.3, 0.1), -0.1),
        (DVec3::new(3., 0., 0.), 2.),
        (DVec3::new(2., 2., 0.), 2f64.sqrt()),
        (DVec3::new(2., 2., 2.), 3f64.sqrt()),
    ] {
        let near = b.nearest(p, 100.).unwrap();
        assert!((near.signed - want).abs() < 1e-12, "{p} {near:?}");
    }
    assert!(b.nearest(DVec3::X * 5., 1.).is_none());
}
#[test]
fn no_triangle_that_reaches_into_a_box_is_left_out() {
    let body = Body::new(&rod(0.2, 1., 32, [0.; 3]));
    let place = DAffine3::from_rotation_translation(glam::DQuat::from_rotation_z(0.7), DVec3::new(0.1, 0.2, 0.));
    let into = Bounds { min: DVec3::new(0., 0.1, -0.05), max: DVec3::new(0.4, 0.5, 0.15) };
    let found = body.reaching(&place, into);
    assert!(found.is_sorted() && found.len() < body.triangles.len());
    for t in (0..body.triangles.len() as u32).filter(|t| !found.contains(t)) {
        let c = body.corners(t).map(|p| place.transform_point3(p));
        let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        assert!(high.cmplt(into.min).any() || low.cmpgt(into.max).any() || turned_away(c, into), "{t}: {c:?}");
    }
}
/// No point of the triangle lies in the box, by a fine grid of them.
fn turned_away([a, b, c]: Tri, into: Bounds) -> bool {
    (0..=20).all(|i| {
        (0..=20 - i).all(|j| {
            let p = a + (b - a) * (f64::from(i) / 20.) + (c - a) * (f64::from(j) / 20.);
            p.cmplt(into.min).any() || p.cmpgt(into.max).any()
        })
    })
}
#[test]
fn the_tree_agrees_with_trying_everything() {
    let (a, b) = (Body::new(&rod(0.3, 1., 40, [0.; 3])), Body::new(&rod(0.2, 0.7, 24, [0.; 3])));
    for i in 0..40 {
        let s = i as f64 * 0.37;
        let place = DAffine3::from_rotation_translation(
            glam::DQuat::from_euler(glam::EulerRot::XYZ, s, s * 2.1, s * 0.7),
            DVec3::new(s.sin(), (s * 1.7).cos(), (s * 0.9).sin()),
        );
        let mut want = f64::INFINITY;
        for s in 0..a.triangles.len() as u32 {
            for t in 0..b.triangles.len() as u32 {
                let q = b.corners(t).map(|p| place.transform_point3(p));
                let n = place.matrix3 * b.normals[t as usize];
                want = want.min(tri::between(a.corners(s), q, a.normals[s as usize], n).0);
            }
        }
        let got = a.gap(&b, &place, 1e9).unwrap();
        assert!((got.distance - want).abs() < 1e-12, "{} {want}", got.distance);
    }
}
#[test]
fn rays_leave_through_the_far_wall() {
    let b = Body::new(&block([1., 2., 3.], [0.; 3]));
    let hit = b.ray(DVec3::ZERO, DVec3::Z, 0., 10.).unwrap();
    assert!((hit.distance - 1.5).abs() < 1e-12);
    assert!(b.ray(DVec3::Z * 4., DVec3::Z, 0., 10.).is_none());
    // Along a face plane, where a slab test divides zero by zero.
    assert!(b.ray(DVec3::new(0.5, 0., -5.), DVec3::Z, 0., 10.).is_some());
}
#[test]
fn sag_matches_the_circle_and_changes_sign_in_a_bore() {
    let (r, n) = (0.3, 32);
    let mut s = rod(r, 1., n, [0.; 3]);
    let want = r * (1. - (std::f64::consts::PI / n as f64).cos());
    let sag = |s: &crate::kernel::Solid| Body::new(s).sag.into_iter().fold(0f64, |a, b| if b.abs() > a.abs() { b } else { a });
    assert!((sag(&s) - want).abs() < want * 0.02, "{} {want}", sag(&s));
    s.turn();
    assert!(sag(&s) < 0.);
}
