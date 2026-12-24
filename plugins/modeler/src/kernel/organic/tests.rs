use super::*;
use crate::kernel::{
    doc::{Axis, EdgeQuery, Op, Relief, Stretch},
    shapes,
    solid::{Solid, SurfaceKind},
};
use glam::{DAffine3, DVec3};

pub fn ball(radius: f64, at: [f64; 3]) -> Solid {
    moved(shapes::build(&Op::Sphere { radius, segments: None }).unwrap(), at)
}
pub fn block(size: [f64; 3], at: [f64; 3]) -> Solid {
    moved(shapes::build(&Op::Box { size, round: 0., segments: None }).unwrap(), at)
}
pub fn rod(radius: f64, height: f64, axis: Axis, at: [f64; 3]) -> Solid {
    moved(shapes::build(&Op::Cylinder { radius, top: None, height, axis, segments: None }).unwrap(), at)
}
fn moved(mut s: Solid, at: [f64; 3]) -> Solid {
    s.transform(DAffine3::from_translation(DVec3::from_array(at)));
    s
}
fn named(mut s: Solid, name: &str, material: u32) -> Solid {
    for x in &mut s.surfaces {
        (x.name, x.material) = (name.into(), Some(material));
    }
    s
}
fn close(s: &Solid) {
    assert!(s.closure().is_closed(), "{:?}", s.closure());
    assert!(s.volume() > 0.);
    s.validate().unwrap();
}
fn code<T>(r: crate::kernel::fault::Result<T>) -> String {
    r.map(|_| "it worked".to_string()).unwrap_or_else(|f| f.code.to_string())
}
/// Largest distance from a point to the nearest point of its mirror image.
fn lopsided(s: &Solid, flip: DVec3) -> f64 {
    let far = |p: &DVec3| s.points.iter().map(|q| (*p * flip).distance_squared(*q)).fold(f64::INFINITY, f64::min);
    s.points.iter().map(far).fold(0., f64::max).sqrt()
}

#[test]
fn one_ball_stays_a_ball() {
    let s = blend(&[&ball(0.1, [0.; 3])], &[], 0.02, None).unwrap();
    close(&s);
    let exact = 4. / 3. * std::f64::consts::PI * 1e-3;
    assert!((s.volume() / exact - 1.).abs() < 0.01, "{}", s.volume() / exact);
    let off = s.points.iter().map(|p| (p.length() - 0.1).abs()).fold(0., f64::max);
    assert!(off < 1e-4, "{off}");
    let (mean, least) = remesh::quality(&s.points, &s.triangles);
    assert!(mean > 48. && least > 20., "{mean} {least} {}", s.triangles.len());
}
#[test]
fn a_ring_of_few_segments_melts_into_a_round_one() {
    let ring = |segments| shapes::build(&Op::Torus { radius: 0.2, tube: 0.04, axis: Axis::Y, segments: Some(segments) }).unwrap();
    let exact = 2. * std::f64::consts::PI.powi(2) * 0.2 * 0.04 * 0.04;
    // The share by which each may miss the volume, and the tube's radius. The
    // tube itself has six sides, which hold 83 percent of a round one.
    for (segments, volume, radius) in [(6, 0.06, 0.25), (8, 0.09, 0.2), (10, 0.1, 0.15), (12, 0.1, 0.15)] {
        for cell in [None, Some(0.011)] {
            let s = blend(&[&ring(segments)], &[], 0.008, cell).unwrap_or_else(|f| panic!("{segments} {cell:?}: {f}"));
            close(&s);
            assert_eq!(s.shells().len(), 1);
            // A ragged surface has much more area than a round one.
            let area = s.area() / (4. * std::f64::consts::PI.powi(2) * 0.2 * 0.04);
            assert!((0.95..1.03).contains(&area), "{segments} {cell:?}: {area} of the area");
            let off = s.points.iter().map(|p| (DVec3::new(p.x.hypot(p.z) - 0.2, p.y, 0.).length() / 0.04 - 1.).abs()).fold(0., f64::max);
            assert!((s.volume() / exact - 1.).abs() < volume && off < radius, "{segments} {cell:?}: {} {off}", s.volume() / exact);
        }
        // With company, and as the shape taken away.
        close(&blend(&[&ring(segments), &ball(0.1, [0.2, 0., 0.])], &[], 0.02, None).unwrap());
        close(&blend(&[&block([0.6, 0.06, 0.6], [0.; 3])], &[&ring(segments)], 0.01, None).unwrap());
    }
}
#[test]
fn a_blend_fills_the_seam_and_keeps_names_and_materials() {
    let (a, b) = (named(ball(0.1, [0.; 3]), "body", 3), named(rod(0.04, 0.4, Axis::X, [0.2, 0., 0.]), "arm", 7));
    let plain = crate::kernel::csg::union(&[&a, &b]).unwrap().volume();
    let mut last = plain * 0.999;
    for radius in [0.015, 0.03, 0.05] {
        let s = blend(&[&a, &b], &[], radius, Some(0.005)).unwrap();
        close(&s);
        assert_eq!(s.shells().len(), 1);
        assert!(s.volume() > last && s.volume() < plain * 1.12, "{radius}: {} after {last}, plain {plain}", s.volume());
        last = s.volume();
        // Each surface is where its source was.
        for (t, &o) in s.owner.iter().enumerate() {
            let (x, surface) = (s.corners(t).iter().sum::<DVec3>().x / 3., &s.surfaces[o as usize]);
            assert_eq!(surface.kind, SurfaceKind::Free);
            assert_eq!(surface.material, Some(if surface.name == "arm" { 7 } else { 3 }));
            assert!(if x > 0.17 { surface.name == "arm" } else { x > 0.05 || surface.name == "body" }, "{} at {x}", surface.name);
        }
        // Even triangles, also along the border between the two materials. The
        // few thin ones sit on the sharp rim of the rod, which keeps its corners.
        let (mean, least) = remesh::quality(&s.points, &s.triangles);
        let thin = s.triangles.iter().filter(|t| remesh::quality(&s.points, &[**t]).1 < 15.).count();
        assert!(mean > 48. && least > 2. && thin * 60 < s.triangles.len(), "{mean} {least} {thin} of {}", s.triangles.len());
    }
}
#[test]
fn a_box_keeps_its_edges_where_nothing_blends() {
    let (a, b) = (block([0.3, 0.1, 0.2], [0.; 3]), ball(0.05, [0., 0.06, 0.]));
    let s = blend(&[&a, &b], &[], 0.02, None).unwrap();
    close(&s);
    for k in 0..8 {
        let corner = DVec3::new(if k & 1 > 0 { 0.15 } else { -0.15 }, if k & 2 > 0 { 0.05 } else { -0.05 }, if k & 4 > 0 { 0.1 } else { -0.1 });
        let near = s.points.iter().map(|p| p.distance(corner)).fold(f64::INFINITY, f64::min);
        assert!(near < 2e-4, "{corner}: {near}");
    }
}
#[test]
fn minus_melts_in() {
    let (a, tool) = (block([0.3, 0.1, 0.3], [0.; 3]), ball(0.06, [0., 0.05, 0.]));
    let sharp = crate::kernel::csg::cut(&a, &[&tool], None).unwrap().volume();
    let s = blend(&[&a], &[&tool], 0.015, None).unwrap();
    close(&s);
    // The rim is rounded off, so a little more is gone than with a plain cut.
    assert!(s.volume() < sharp && s.volume() > sharp * 0.99, "{} {sharp}", s.volume());
    assert_eq!(code(blend(&[&a], &[&ball(0.05, [0., 1., 0.])], 0.01, None)), "blend_missed");
    assert_eq!(code(blend(&[&a], &[&block([1.; 3], [0.; 3])], 0.01, None)), "blend_removed_everything");
}
#[test]
fn a_blend_is_symmetric_and_the_same_every_time() {
    let arm = |x: f64| rod(0.03, 0.3, Axis::X, [x, 0.05, 0.]);
    let (body, l, r) = (ball(0.1, [0.; 3]), arm(-0.18), arm(0.18));
    let s = blend(&[&body, &l, &r], &[], 0.03, None).unwrap();
    let again = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap().install(|| blend(&[&body, &l, &r], &[], 0.03, None).unwrap());
    assert!(s.points == again.points && s.triangles == again.triangles && s.owner == again.owner);
    let turned = blend(&[&r, &body, &l], &[], 0.03, None).unwrap();
    assert!((turned.volume() / s.volume() - 1.).abs() < 1e-4);
    // The surface matches its mirror image. Its triangles need not.
    let body = crate::kernel::check::body::Body::new(&s);
    let off = s.points.iter().map(|p| body.nearest(*p * DVec3::new(-1., 1., 1.), f64::INFINITY).unwrap().signed.abs()).fold(0., f64::max);
    assert!(off < 1e-3, "{off}");
}
#[test]
fn thin_parts_are_refused_with_a_cell_that_works() {
    let (a, wire) = (ball(0.2, [0.; 3]), named(rod(0.003, 0.5, Axis::X, [0.3, 0., 0.]), "whisker", 0));
    let f = blend(&[&a, &wire], &[], 0.02, Some(0.02)).unwrap_err();
    assert_eq!(f.code, "blend_too_thin");
    assert!(f.message.contains("whisker") && f.message.contains("5.5"), "{f}");
    let cell: f64 = f.fix.split("cell: ").nth(1).unwrap().split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap().trim_end_matches('.').parse().unwrap();
    let s = blend(&[&a, &wire], &[], 0.02, Some(cell)).unwrap();
    close(&s);
    assert!(s.bounds().unwrap().max.x > 0.54);
}
#[test]
fn blends_refuse_bad_numbers() {
    let a = ball(0.1, [0.; 3]);
    let mut open = a.clone();
    open.triangles.pop();
    open.owner.pop();
    for (got, want) in [
        (blend(&[], &[], 0.1, None), "empty_input"),
        (blend(&[&a], &[], -1., None), "blend_radius"),
        (blend(&[&a], &[], 0.01, Some(0.)), "blend_cell"),
        (blend(&[&a], &[], 0.01, Some(1e-6)), "blend_too_fine"),
        (blend(&[&open], &[], 0.01, None), "blend_open"),
    ] {
        assert_eq!(code(got), want);
    }
}

#[test]
fn subdividing_rounds_a_box_evenly() {
    let cube = block([1.; 3], [0.; 3]);
    let mut last = 1.;
    for levels in 1..=4 {
        let s = subdivide(&cube, levels, None, None).unwrap();
        close(&s);
        assert_eq!(s.triangles.len(), 12 * 4usize.pow(levels));
        assert!(s.volume() < last);
        last = s.volume();
        for flip in [DVec3::new(-1., 1., 1.), DVec3::new(1., -1., 1.), DVec3::new(1., 1., -1.)] {
            assert!(lopsided(&s, flip) < 1e-12);
        }
        assert_eq!(s.surfaces.len(), cube.surfaces.len());
    }
}
#[test]
fn keep_and_hold_save_the_form() {
    let cube = block([1.; 3], [0.; 3]);
    let word = |w: &str| EdgeQuery::Word(w.into());
    let volume = |keep: Option<&str>, hold| {
        let s = subdivide(&cube, 3, keep.map(word).as_ref(), hold).unwrap();
        close(&s);
        s.volume()
    };
    assert!((volume(Some("all"), None) - 1.).abs() < 1e-12);
    let v = [volume(None, None), volume(Some("all"), Some(0.5)), volume(Some("all"), Some(1.)), volume(Some("all"), Some(1.5)), volume(Some("all"), Some(2.5))];
    assert!(v.windows(2).all(|w| w[0] < w[1] - 0.01), "{v:?}");
    // One sharp face: its rim is still in the plane it was in.
    let s = subdivide(&cube, 3, Some(&word("bottom")), None).unwrap();
    let floor: Vec<_> = s.points.iter().filter(|p| (p.y + 0.5).abs() < 1e-9).collect();
    assert!(floor.len() > 20 && s.bounds().unwrap().max.y < 0.45);
    for (got, want) in [
        (subdivide(&cube, 0, None, None), "subdivide_levels"),
        (subdivide(&cube, 6, None, None), "subdivide_levels"),
        (subdivide(&cube, 2, None, Some(-1.)), "subdivide_hold"),
        (subdivide(&ball(1., [0.; 3]), 5, None, None), "too_many_triangles"),
    ] {
        assert_eq!(code(got), want);
    }
}

#[test]
fn reduce_meets_its_budget_with_even_triangles() {
    let (body, arm) = (named(ball(0.1, [0.; 3]), "body", 0), named(rod(0.03, 0.3, Axis::X, [0.18, 0., 0.]), "arm", 1));
    let s = blend(&[&body, &arm], &[], 0.03, Some(0.006)).unwrap();
    for want in [2000, 800, 300] {
        let r = reduce(&s, want).unwrap();
        close(&r);
        assert!(r.triangles.len() <= want as usize && r.triangles.len() * 10 >= want as usize * 7, "{} for {want}", r.triangles.len());
        assert!((r.volume() / s.volume() - 1.).abs() < 0.01, "{want}: {}", r.volume() / s.volume());
        let (mean, least) = remesh::quality(&r.points, &r.triangles);
        println!("{want}: {} triangles, angles {mean:.1} and {least:.1}, volume {:.4}", r.triangles.len(), r.volume() / s.volume());
        assert!(mean > 38. && least > 3., "{want}: {mean} {least}");
        assert_eq!(r.surfaces.iter().map(|x| x.material).collect::<std::collections::BTreeSet<_>>().len(), 2);
    }
    assert_eq!(reduce(&s, 1_000_000).unwrap(), s);
    assert_eq!(code(reduce(&s, 3)), "reduce_too_few");
}

fn rough(by: f64, size: f64, relief: Relief, seed: u32) -> Rough {
    Rough { by, size, relief, seed, detail: None, stretch: Stretch::default() }
}
#[test]
fn bark_runs_along_a_limb_whichever_way_it_points() {
    for (axis, relief) in [(Axis::X, Relief::Ridged), (Axis::Y, Relief::Ridged), (Axis::Z, Relief::Plates)] {
        let s = rod(0.1, 1., axis, [0.; 3]);
        let bark = displace(&s, &Rough { stretch: Stretch::Along(6.), detail: Some(1), ..rough(0.008, 0.05, relief, 2) }).unwrap();
        close(&bark);
        let body = crate::kernel::check::body::Body::new(&bark);
        let along = axis.vector();
        let side = along.any_orthonormal_vector();
        // The height of the bark at a place along the limb and around it.
        let height = |x: f64, turn: f64| {
            let way = side * turn.cos() + along.cross(side) * turn.sin();
            body.ray(along * x, way, 1e-6, 1.).unwrap().distance
        };
        let (mut long, mut wide) = (0., 0.);
        for i in 0..400 {
            let (x, turn) = (-0.35 + 0.7 * f64::from(i) / 400., f64::from(i) * 0.731);
            long += (height(x + 0.02, turn) - height(x, turn)).powi(2);
            wide += (height(x, turn + 0.2) - height(x, turn)).powi(2);
        }
        assert!(long.sqrt() * 2. < wide.sqrt(), "{axis:?} {relief:?}: {} along, {} around", long.sqrt(), wide.sqrt());
    }
}
#[test]
fn displacing_stays_in_reach_and_follows_its_seed() {
    let s = ball(0.2, [0.; 3]);
    for relief in [Relief::Soft, Relief::Ridged, Relief::Plates] {
        let make = |seed| displace(&s, &rough(0.01, 0.08, relief, seed)).unwrap();
        let a = make(1);
        close(&a);
        assert_eq!(a.shells().len(), 1);
        let reach = a.points.iter().map(|p| p.length() - 0.2);
        let (lo, hi) = reach.fold((0f64, 0f64), |(lo, hi), x| (lo.min(x), hi.max(x)));
        assert!(lo > -0.0115 && hi < 0.0115 && hi - lo > 0.006, "{relief:?}: {lo} {hi}");
        assert!(a == make(1) && a.points != make(2).points, "{relief:?}");
    }
    for (got, want) in [
        (rough(0., 0.1, Relief::Soft, 0), "displace_size"),
        (rough(0.2, 0.1, Relief::Soft, 0), "displace_steep"),
        (rough(0.19, 0.3, Relief::Soft, 0), "displace_too_deep"),
        (rough(1e-4, 1e-3, Relief::Soft, 0), "displace_too_fine"),
        (Rough { detail: Some(9), ..rough(0.01, 0.1, Relief::Soft, 0) }, "displace_detail"),
        (Rough { stretch: Stretch::Along(40.), ..rough(0.01, 0.1, Relief::Soft, 0) }, "displace_stretch"),
        (Rough { stretch: Stretch::Axes([1., 0., 1.]), ..rough(0.01, 0.1, Relief::Soft, 0) }, "displace_stretch"),
    ] {
        assert_eq!(code(displace(&s, &got)), want);
    }
}
