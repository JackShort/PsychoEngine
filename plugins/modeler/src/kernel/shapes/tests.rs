use super::*;
use crate::kernel::{
    edges,
    profile::{TOLERANCE, circle_count},
    solid::SurfaceKind,
};
use serde_json::json;
use std::f64::consts::PI;

fn op(v: serde_json::Value) -> Op {
    serde_json::from_value(v).unwrap()
}
/// Build and check what every shape promises.
fn make(v: serde_json::Value) -> Solid {
    let o = op(v);
    let s = build(&o).unwrap_or_else(|e| panic!("{o:?}: {e}"));
    let c = s.closure();
    assert!(c.is_closed() && c.degenerate == 0, "{o:?}: {c:?}");
    assert!(s.volume() > 0.);
    assert!(s.surfaces.iter().all(|x| !x.name.is_empty()));
    assert_eq!(s, build(&o).unwrap(), "same input, same bytes");
    s
}
fn fault(v: serde_json::Value) -> Box<Fault> {
    let o = op(v);
    let e = build(&o).expect_err(&format!("{o:?} should fail"));
    assert!(!e.message.is_empty() && !e.fix.is_empty(), "{e}");
    e
}
fn names(s: &Solid) -> Vec<&str> {
    let mut n: Vec<&str> = s.surfaces.iter().map(|x| x.name.as_str()).collect();
    n.sort_unstable();
    n
}
/// Average direction of a named surface.
fn facing(s: &Solid, name: &str) -> DVec3 {
    pressure(s, name).normalize_or_zero()
}
/// Sum of a named surface's normals by area. Zero when it wraps around.
fn pressure(s: &Solid, name: &str) -> DVec3 {
    let i = s.surfaces.iter().position(|x| x.name == name).unwrap_or_else(|| panic!("no {name} in {:?}", names(s))) as u32;
    (0..s.triangles.len()).filter(|&t| s.owner[t] == i).map(|t| s.cross(t)).sum()
}
fn kind(s: &Solid, name: &str) -> SurfaceKind {
    s.surfaces.iter().find(|x| x.name == name).unwrap().kind
}
fn close(a: f64, b: f64, share: f64) {
    assert!((a - b).abs() <= share * b.abs().max(1e-12), "{a} is not within {share} of {b}");
}
fn bounds(s: &Solid, min: [f64; 3], max: [f64; 3]) {
    let b = s.bounds().unwrap();
    assert!((b.min - DVec3::from(min)).length() < 1e-9 && (b.max - DVec3::from(max)).length() < 1e-9, "{b:?}");
}
/// Every point has a mirror image across the plane.
fn mirrored(s: &Solid, axis: DVec3) {
    for &p in &s.points {
        let q = p - axis * 2. * p.dot(axis);
        assert!(s.points.iter().any(|r| r.distance(q) < 1e-9), "{p} has no mirror image");
    }
}
/// Largest ratio of longest edge to height among the triangles of a surface.
fn worst_shape(s: &Solid) -> f64 {
    (0..s.triangles.len())
        .map(|t| {
            let [a, b, c] = s.corners(t);
            let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
            long * long / s.cross(t).length()
        })
        .fold(0., f64::max)
}
/// Share of volume an n-sided circle loses.
fn polygon(n: u32) -> f64 {
    let a = 2. * PI / f64::from(n);
    a.sin() / a
}

#[test]
fn a_box_names_its_six_sides() {
    let s = make(json!({"op":"box","size":[1.,2.,3.]}));
    close(s.volume(), 6., 1e-12);
    bounds(&s, [-0.5, -1., -1.5], [0.5, 1., 1.5]);
    assert_eq!((s.points.len(), s.triangles.len()), (8, 12));
    for (name, out) in [("top", DVec3::Y), ("bottom", -DVec3::Y), ("front", -DVec3::Z), ("back", DVec3::Z), ("left", -DVec3::X), ("right", DVec3::X)] {
        assert!(facing(&s, name).distance(out) < 1e-12, "{name}");
    }
    assert_eq!(edges::chains(&s).len(), 12);
}

#[test]
fn a_rounded_box_has_true_spherical_corners() {
    let (size, r) = ([1., 0.6, 0.4], 0.1);
    let s = make(json!({"op":"box","size":size,"round":r,"segments":12}));
    bounds(&s, [-0.5, -0.3, -0.2], [0.5, 0.3, 0.2]);
    let [a, b, c] = size.map(|x| x - 2. * r);
    let exact = a * b * c + 2. * r * (a * b + b * c + c * a) + PI * r * r * (a + b + c) + 4. / 3. * PI * r.powi(3);
    close(s.volume(), exact, 0.002);
    assert_eq!(names(&s), ["back", "bottom", "front", "left", "right", "round", "top"]);
    assert_eq!(kind(&s, "round"), SurfaceKind::Bevel);
    // Every point is exactly the radius away from the inner box.
    let inner = DVec3::new(a, b, c) * 0.5;
    for p in &s.points {
        let d = p.distance(p.clamp(-inner, inner));
        assert!((d - r).abs() < 1e-12, "{p} is {d} out");
    }
    for axis in DVec3::AXES {
        mirrored(&s, axis);
    }
    // The largest round that fits turns a cube into a ball.
    let ball = make(json!({"op":"box","size":[1.,1.,1.],"round":0.5,"segments":16}));
    close(ball.volume(), PI / 6., 0.006);
    assert_eq!(names(&ball), ["round"]);
    let e = fault(json!({"op":"box","size":[1.,1.,0.2],"round":0.15}));
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("round_too_big", "`round: 0.1`"));
}

#[test]
fn round_shapes_match_their_formulas() {
    let n = 60;
    for axis in ["x", "y", "z"] {
        let s = make(json!({"op":"cylinder","radius":0.5,"height":2.,"axis":axis,"segments":n}));
        close(s.volume(), PI * 0.25 * 2. * polygon(n), 1e-9);
        assert_eq!(names(&s), ["bottom", "side", "top"]);
        let out = op(json!({"op":"cylinder","radius":1.,"height":1.,"axis":axis}));
        let Op::Cylinder { axis, .. } = out else { unreachable!() };
        assert!(facing(&s, "top").distance(axis.vector()) < 1e-9 && facing(&s, "bottom").distance(-axis.vector()) < 1e-9);
        assert!(pressure(&s, "side").length() < 1e-9);
        let b = s.bounds().unwrap();
        assert!((b.size() - (DVec3::ONE + axis.vector())).length() < 1e-9 && b.center().length() < 1e-9);
        assert_eq!((kind(&s, "side"), kind(&s, "top")), (SurfaceKind::Curved, SurfaceKind::Flat));
    }
    let cone = make(json!({"op":"cylinder","radius":0.5,"top":0.,"height":1.,"segments":n}));
    close(cone.volume(), PI * 0.25 / 3. * polygon(n), 1e-9);
    assert_eq!(names(&cone), ["bottom", "side"]);
    let upside = make(json!({"op":"cylinder","radius":0.,"top":0.5,"height":1.,"segments":n}));
    close(upside.volume(), cone.volume(), 1e-9);
    assert_eq!(names(&upside), ["side", "top"]);
    let tube = make(json!({"op":"tube","radius":0.5,"wall":0.1,"height":1.,"axis":"x","segments":n}));
    close(tube.volume(), PI * (0.25 - 0.16) * polygon(n), 1e-9);
    assert_eq!(names(&tube), ["bore", "bottom", "side", "top"]);
    let ball = make(json!({"op":"sphere","radius":0.5,"segments":96}));
    close(ball.volume(), PI / 6., 0.003);
    bounds(&ball, [-0.5; 3], [0.5; 3]);
    let capsule = make(json!({"op":"capsule","radius":0.2,"height":1.,"axis":"z","segments":96}));
    close(capsule.volume(), PI * 0.04 * 0.6 + 4. / 3. * PI * 0.008, 0.003);
    bounds(&capsule, [-0.2, -0.2, -0.5], [0.2, 0.2, 0.5]);
    let torus = make(json!({"op":"torus","radius":0.5,"tube":0.1,"segments":240}));
    close(torus.volume(), 2. * PI * PI * 0.5 * 0.01, 0.02);
    for s in [&cone, &tube, &ball, &capsule, &torus] {
        for axis in DVec3::AXES {
            if s.bounds().unwrap().center().length() < 1e-9 && !std::ptr::eq(s, &raw const cone) {
                mirrored(s, axis);
            }
        }
    }
}

#[test]
fn small_curves_are_cheap_and_large_ones_smooth() {
    assert_eq!(circle_count(0.004, TOLERANCE), 8);
    assert_eq!(circle_count(0.3, TOLERANCE), 48);
    let mut last = 0;
    for r in [0.002, 0.01, 0.05, 0.2, 1., 20.] {
        let n = circle_count(r, TOLERANCE);
        assert!(n >= last && n.is_multiple_of(4) && n <= 48, "{r}: {n}");
        let gap = r * (1. - (PI / f64::from(n)).cos());
        assert!(n == 8 || gap <= TOLERANCE.max(0.0025 * r) + 1e-12);
        last = n;
    }
}

#[test]
fn extrusions_name_walls_by_corner() {
    let area = 0.8;
    for axis in ["x", "y", "z"] {
        let s = make(json!({"op":"extrude","profile":{"kind":"rect","size":[2.,0.4]},"height":0.5,"axis":axis}));
        close(s.volume(), area * 0.5, 1e-12);
        assert_eq!(names(&s), ["bottom", "side.0", "side.1", "side.2", "side.3", "top"]);
        assert!(s.surfaces.iter().all(|x| x.kind == SurfaceKind::Flat));
        let b = s.bounds().unwrap();
        let expect = match axis {
            "x" => [0.5, 0.4, 2.],
            "y" => [2., 0.5, 0.4],
            _ => [2., 0.4, 0.5],
        };
        assert!((b.size() - DVec3::from(expect)).length() < 1e-12 && b.center().length() < 1e-12);
    }
    let upright = make(json!({"op":"extrude","profile":{"kind":"rect","size":[2.,0.4]},"height":0.5}));
    assert!(facing(&upright, "side.0").distance(-DVec3::Z) < 1e-12 && facing(&upright, "side.1").distance(DVec3::X) < 1e-12);
    let round = make(json!({"op":"extrude","profile":{"kind":"circle","radius":0.5,"segments":8},"height":0.5}));
    assert_eq!(names(&round), ["bottom", "side", "top"]);
    let hex = make(json!({"op":"extrude","profile":{"kind":"ngon","sides":6,"radius":0.5},"height":0.5}));
    assert_eq!(names(&hex).len(), 8);
    let soft = make(json!({"op":"extrude","profile":{"kind":"rect","size":[2.,0.4],"round":0.1},"height":0.5}));
    assert_eq!(names(&soft), ["bottom", "side", "top"]);
}

#[test]
fn extrusions_keep_holes_taper_and_twist() {
    let plate = json!({"kind":"polygon","points":[[-1.,-1.],[1.,-1.],[1.,1.],[-1.,1.]],
        "holes":[[[-0.5,-0.2],[-0.1,-0.2],[-0.1,0.2],[-0.5,0.2]],[[0.1,-0.2],[0.5,-0.2],[0.5,0.2],[0.1,0.2]]]});
    let s = make(json!({"op":"extrude","profile":plate,"height":0.1,"axis":"z"}));
    close(s.volume(), (4. - 2. * 0.16) * 0.1, 1e-12);
    assert!(names(&s).contains(&"hole.1.3") && s.surfaces[0].kind == SurfaceKind::Flat);
    let square = json!({"kind":"rect","size":[1.,1.]});
    let pyramid = make(json!({"op":"extrude","profile":square,"height":1.,"taper":0.}));
    close(pyramid.volume(), 1. / 3., 1e-12);
    assert_eq!((names(&pyramid).len(), pyramid.points.len()), (5, 5));
    let slope = make(json!({"op":"extrude","profile":square,"height":1.,"taper":0.5}));
    close(slope.volume(), (1. + 0.5 + 0.25) / 3., 1e-12);
    let twisted = make(json!({"op":"extrude","profile":square,"height":1.,"twist":90.}));
    close(twisted.volume(), 1., 0.01);
    assert_eq!(kind(&twisted, "side.0"), SurfaceKind::Curved);
    // Counter-clockwise seen from the far end, on every axis.
    for axis in ["x", "y", "z"] {
        let s = make(json!({"op":"extrude","profile":{"kind":"moved","of":{"kind":"rect","size":[0.1,0.1]},"by":[1.,0.]},"height":1.,"axis":axis,"twist":90.}));
        let Op::Extrude { axis, .. } = op(json!({"op":"extrude","profile":square,"height":1.,"axis":axis})) else { unreachable!() };
        let [u, _, w] = plane(axis);
        let far = s.points.iter().max_by(|a, b| a.dot(w).total_cmp(&b.dot(w))).unwrap();
        assert!(far.dot(w.cross(u)) > 0.9, "{axis:?} {far}");
    }
}

#[test]
fn a_wedge_slopes_to_the_front() {
    let s = make(json!({"op":"wedge","size":[1.,1.,2.],"lip":0.25}));
    close(s.volume(), 2. * (1. + 0.25) / 2., 1e-12);
    assert_eq!(names(&s), ["back", "bottom", "front", "left", "right", "top"]);
    assert!(facing(&s, "top").z < 0. && facing(&s, "top").y > 0. && facing(&s, "front").distance(-DVec3::Z) < 1e-12);
    let sharp = make(json!({"op":"wedge","size":[1.,1.,2.]}));
    close(sharp.volume(), 1., 1e-12);
    assert_eq!(names(&sharp), ["back", "bottom", "left", "right", "top"]);
    make(json!({"op":"wedge","size":[1.,1.,2.],"lip":1.}));
}

#[test]
fn bad_sizes_explain_themselves() {
    for (v, code) in [
        (json!({"op":"box","size":[1.,0.,1.]}), "size_not_positive"),
        (json!({"op":"box","size":[1.,1e-7,1.]}), "size_too_small"),
        (json!({"op":"box","size":[1.,20000.,1.]}), "coordinate_range"),
        (json!({"op":"cylinder","radius":-0.2,"height":1.}), "size_not_positive"),
        (json!({"op":"cylinder","radius":0.,"height":1.}), "size_not_positive"),
        (json!({"op":"cylinder","radius":1.,"height":1.,"segments":2}), "count_range"),
        (json!({"op":"tube","radius":0.1,"wall":0.1,"height":1.}), "wall_too_thick"),
        (json!({"op":"tube","radius":0.1,"wall":0.2,"height":1.}), "wall_too_thick"),
        (json!({"op":"capsule","radius":0.5,"height":0.9}), "capsule_too_short"),
        (json!({"op":"torus","radius":0.2,"tube":0.2}), "tube_too_thick"),
        (json!({"op":"wedge","size":[1.,1.,1.],"lip":1.5}), "lip_too_high"),
        (json!({"op":"extrude","profile":{"kind":"rect","size":[1.,1.]},"height":1.,"taper":-1.}), "taper_negative"),
        (json!({"op":"extrude","profile":{"kind":"rect","size":[1.,1.]},"height":0.}), "size_not_positive"),
    ] {
        assert_eq!(fault(v.clone()).code, code, "{v}");
    }
    let e = fault(json!({"op":"cylinder","radius":-0.2,"height":1.}));
    assert_eq!((e.message.as_str(), e.fix.as_str()), ("`radius` is -0.2. It must be greater than 0.", "`radius: 0.2`"));
}

#[test]
fn a_revolve_names_its_ends_and_part_turns_have_caps() {
    let rod = json!({"kind":"polygon","points":[[0.,0.],[0.3,0.],[0.3,1.],[0.,1.]]});
    let s = make(json!({"op":"revolve","profile":rod,"segments":48}));
    close(s.volume(), PI * 0.09 * polygon(48), 1e-9);
    assert_eq!(names(&s), ["bottom", "side", "top"]);
    bounds(&s, [-0.3, 0., -0.3], [0.3, 1., 0.3]);
    let ring = json!({"kind":"polygon","points":[[0.2,0.],[0.3,0.],[0.3,0.1],[0.2,0.1]]});
    let washer = make(json!({"op":"revolve","profile":ring,"axis":"x","segments":48}));
    close(washer.volume(), PI * 0.05 * 0.1 * polygon(48), 1e-9);
    assert!(facing(&washer, "top").distance(DVec3::X) < 1e-9);
    for axis in ["x", "y", "z"] {
        let half = make(json!({"op":"revolve","profile":rod,"angle":90.,"segments":12,"axis":axis}));
        close(half.volume(), PI * 0.09 / 4. * polygon(48), 1e-9);
        assert_eq!(names(&half), ["bottom", "end", "side", "start", "top"]);
        // Starts on the outline's own first axis and turns counter-clockwise.
        let Op::Revolve { axis, .. } = op(json!({"op":"revolve","profile":rod,"axis":axis})) else { unreachable!() };
        let [u, _, w] = plane(axis);
        assert!(facing(&half, "start").distance(-w.cross(u)) < 1e-9);
        assert!(facing(&half, "end").distance(-u) < 1e-9);
    }
    let goblet = json!({"kind":"polygon","points":[[0.,0.],[0.3,0.],[0.05,0.1],[0.05,0.5],[0.3,0.9],[0.25,0.9],[0.,0.55]]});
    let s = make(json!({"op":"revolve","profile":goblet}));
    assert_eq!(names(&s), ["bottom", "side.0", "side.1", "side.2", "side.3", "top"]);
    let hollow = json!({"kind":"cut","from":{"kind":"moved","of":{"kind":"circle","radius":0.2},"by":[0.5,0.]},
        "tools":[{"kind":"moved","of":{"kind":"circle","radius":0.1},"by":[0.5,0.]}]});
    let s = make(json!({"op":"revolve","profile":hollow,"segments":120}));
    close(s.volume(), 2. * PI * 0.5 * PI * 0.03, 0.01);
    assert_eq!(names(&s), ["hole.0", "side"]);
    let e = fault(json!({"op":"revolve","profile":{"kind":"circle","radius":0.5}}));
    assert_eq!(e.code, "revolve_crosses_axis");
    assert!(e.fix.contains("[0.5, 0]"), "{}", e.fix);
    assert_eq!(fault(json!({"op":"revolve","profile":rod,"angle":0.})).code, "angle_range");
    assert_eq!(fault(json!({"op":"revolve","profile":rod,"angle":400.})).code, "angle_range");
}

#[test]
fn a_ball_turned_from_a_half_circle_closes_at_its_poles() {
    let half = json!({"kind":"outline","start":[0.,-0.5],"segments":[{"to":"arc","through":[0.5,0.],"end":[0.,0.5]}]});
    let s = make(json!({"op":"revolve","profile":half}));
    close(s.volume(), PI / 6., 0.01);
    assert_eq!(names(&s), ["side"]);
}

#[test]
fn straight_sweeps_equal_extrusions() {
    let area = 0.06;
    for (to, look) in [([0., 0., -1.], "forward"), ([0., 2., 0.], "up"), ([1., 0., 0.], "right"), ([1., 1., 1.], "slanted")] {
        let s = make(json!({"op":"sweep","profile":{"kind":"rect","size":[0.3,0.2]},"path":{"kind":"line","points":[[0.,0.,0.],to]}}));
        close(s.volume(), area * DVec3::from(to).length(), 1e-9);
        assert_eq!(names(&s), ["end", "side.0", "side.1", "side.2", "side.3", "start"], "{look}");
        assert!(facing(&s, "end").distance(DVec3::from(to).normalize()) < 1e-9);
        assert_eq!(s.triangles.len(), 12);
    }
    // Looking along a level path, the outline's first coordinate is to the
    // right and its second is up.
    let mark = json!({"kind":"moved","of":{"kind":"rect","size":[0.1,0.1]},"by":[1.,2.]});
    let s = make(json!({"op":"sweep","profile":mark,"path":{"kind":"line","points":[[0.,0.,0.],[0.,0.,-1.]]}}));
    assert!((s.bounds().unwrap().center() - DVec3::new(1., 2., -0.5)).length() < 1e-9);
}

#[test]
fn corners_are_mitred_and_bends_are_round() {
    let l = json!([[0., 0., 0.], [1., 0., 0.], [1., 0., -1.]]);
    let square = json!({"kind":"rect","size":[0.2,0.2]});
    let s = make(json!({"op":"sweep","profile":square,"path":{"kind":"line","points":l}}));
    // A mitre keeps the length along the middle.
    close(s.volume(), 0.04 * 2., 1e-9);
    bounds(&s, [0., -0.1, -1.], [1.1, 0.1, 0.1]);
    assert_eq!(names(&s).len(), 10);
    assert!(s.surfaces.iter().all(|x| x.kind == SurfaceKind::Flat));
    let pipe = make(json!({"op":"sweep","profile":{"kind":"circle","radius":0.1,"segments":48},"segments":24,
        "path":{"kind":"line","points":l,"round":0.3}}));
    let length = 2. * 0.7 + 0.3 * PI / 2.;
    close(pipe.volume(), PI * 0.01 * length * polygon(48), 0.002);
    assert_eq!(names(&pipe), ["end", "side", "start"]);
    let frame = make(json!({"op":"sweep","profile":square,"path":{"kind":"line","closed":true,
        "points":[[-1.,-1.,0.],[1.,-1.,0.],[1.,1.,0.],[-1.,1.,0.]]}}));
    close(frame.volume(), 0.04 * 8., 1e-9);
    assert_eq!((frame.points.len(), frame.surfaces.len()), (16, 16));
    for axis in DVec3::AXES {
        mirrored(&frame, axis);
    }
}

#[test]
fn closed_paths_meet_without_a_twist_seam() {
    // A loop that rises and falls turns its frames, so the ends must be fitted.
    let points: Vec<[f64; 3]> = (0..8)
        .map(|i| f64::from(i) * PI / 4.)
        .map(|a| [a.cos(), 0.4 * (2. * a).sin() + 0.2 * a.cos(), a.sin()])
        .collect();
    let s = make(json!({"op":"sweep","profile":{"kind":"rect","size":[0.2,0.05]},"path":{"kind":"spline","points":points,"closed":true}}));
    assert_eq!(names(&s), ["side.0", "side.1", "side.2", "side.3"]);
    // No facet is skewed: with a seam, one row would shear across.
    let long = (0..s.triangles.len()).map(|t| {
        let [a, b, c] = s.corners(t);
        a.distance(b).max(b.distance(c)).max(c.distance(a))
    });
    let (most, mean) = (long.clone().fold(0., f64::max), long.sum::<f64>() / s.triangles.len() as f64);
    assert!(most < mean * 1.6, "{most} against {mean}");
}

#[test]
fn a_helix_keeps_its_outline_upright() {
    let path = json!({"kind":"helix","radius":0.5,"pitch":0.2,"turns":3.});
    let s = make(json!({"op":"sweep","profile":{"kind":"rect","size":[0.1,0.05]},"path":path,"segments":64}));
    let length = 3. * ((2. * PI * 0.5f64).powi(2) + 0.04).sqrt();
    close(s.volume(), 0.005 * length, 0.005);
    let b = s.bounds().unwrap();
    assert!((b.size().y - 0.65).abs() < 0.002 && b.center().y.abs() < 1e-9 && (b.max.x - 0.55).abs() < 0.002, "{b:?}");
    let left = make(json!({"op":"sweep","profile":{"kind":"rect","size":[0.1,0.05]},
        "path":{"kind":"helix","radius":0.5,"pitch":0.2,"turns":-3.},"segments":64}));
    close(left.volume(), s.volume(), 1e-9);
    assert!((left.bounds().unwrap().size() - b.size()).length() < 1e-9);
}

#[test]
fn sweeps_scale_and_twist_along_the_path() {
    let line = json!({"kind":"line","points":[[0.,0.,0.],[0.,1.,0.]]});
    let round = json!({"kind":"circle","radius":0.1,"segments":48});
    let cone = make(json!({"op":"sweep","profile":round,"path":line,"scale":[1.,0.]}));
    close(cone.volume(), PI * 0.01 / 3. * polygon(48), 1e-9);
    assert_eq!(names(&cone), ["side", "start"]);
    let horn = make(json!({"op":"sweep","profile":round,"path":line,"scale":[1.,0.5,1.]}));
    let waist = horn.points.iter().filter(|p| (p.y - 0.5).abs() < 1e-9).map(|p| p.x.hypot(p.z)).fold(0., f64::max);
    close(waist, 0.05, 1e-9);
    let bar = make(json!({"op":"sweep","profile":{"kind":"rect","size":[0.1,0.1]},"path":line,"twist":180.}));
    close(bar.volume(), 0.01, 0.02);
}

#[test]
fn bad_paths_explain_themselves() {
    let sweep = |profile: serde_json::Value, path: serde_json::Value| json!({"op":"sweep","profile":profile,"path":path});
    let thick = json!({"kind":"circle","radius":0.3});
    let l = json!([[0., 0., 0.], [1., 0., 0.], [1., 1., 0.]]);
    for (v, code, fix) in [
        (sweep(thick.clone(), json!({"kind":"line","points":l,"round":0.2})), "bend_too_tight", "`round: 0.31"),
        (sweep(thick.clone(), json!({"kind":"line","points":l,"round":1.2})), "bend_too_big", "`round: 1`"),
        (sweep(thick.clone(), json!({"kind":"line","points":[[0.,0.,0.],[1.,0.,0.],[1.,0.2,0.],[2.,0.2,0.]]})), "", ""),
        (sweep(thick.clone(), json!({"kind":"line","points":[[0.,0.,0.],[1.,0.,0.],[1.,0.2,0.],[0.,0.2,0.]]})), "bend_too_tight", "further apart"),
        (sweep(thick.clone(), json!({"kind":"line","points":[[0.,0.,0.],[1.,0.,0.],[0.,0.01,0.]]})), "path_doubles_back", "`round`"),
        (sweep(thick.clone(), json!({"kind":"line","points":[[0.,0.,0.]]})), "path_too_short", "points"),
        (sweep(thick.clone(), json!({"kind":"line","points":[[0.,0.,0.],[0.,0.,0.]]})), "path_points_repeat", "remove"),
        (sweep(thick.clone(), json!({"kind":"helix","radius":1.,"pitch":0.5,"turns":2.})), "helix_overlaps", "`pitch: 0.66"),
        (sweep(thick.clone(), json!({"kind":"helix","radius":0.1,"pitch":0.7,"turns":1.})), "bend_too_tight", "`radius: 0.31"),
        (sweep(thick.clone(), json!({"kind":"spline","points":[[0.,0.,0.],[0.3,0.,0.],[0.3,0.3,0.],[0.,0.3,0.]]})), "bend_too_tight", "spread"),
        (json!({"op":"sweep","profile":thick,"path":{"kind":"line","points":l},"scale":[1.,0.,1.]}), "scale_range", "`scale"),
        (json!({"op":"sweep","profile":thick,"path":{"kind":"spline","closed":true,"points":[[0.,0.,0.],[5.,0.,0.],[0.,5.,0.]]},"twist":90.}), "seam_mismatch", "`twist: 360`"),
        (json!({"op":"sweep","profile":thick,"path":{"kind":"spline","closed":true,"points":[[0.,0.,0.],[5.,0.,0.],[0.,5.,0.]]},"scale":[1.,0.5]}), "seam_mismatch", "`scale`"),
    ] {
        if code.is_empty() {
            make(v);
            continue;
        }
        let e = fault(v.clone());
        assert_eq!(e.code, code, "{v}: {e}");
        assert!(e.fix.contains(fix), "{e}");
    }
    // All tight bends are named at once, each of them once.
    let e = fault(sweep(thick.clone(), json!({"kind":"line","points":[[0.,0.,0.],[2.,0.,0.],[2.,0.,2.],[4.,0.,2.]],"round":0.2})));
    assert!(e.message.contains("Near [1.8") && e.message.contains("too tight near [2") && e.message.matches('[').count() == 2, "{e}");
    // The suggested values work.
    let e = fault(sweep(json!({"kind":"circle","radius":0.3}), json!({"kind":"line","points":l,"round":0.2})));
    let round: f64 = e.fix.trim_start_matches("`round: ").split('`').next().unwrap().parse().unwrap();
    make(sweep(json!({"kind":"circle","radius":0.3}), json!({"kind":"line","points":l,"round":round})));
}

#[test]
fn lofts_match_unequal_outlines() {
    let at = |profile: serde_json::Value, y: f64| json!({"profile":profile,"at":[0.,y,0.]});
    let square = json!({"kind":"rect","size":[1.,1.]});
    let same = make(json!({"op":"loft","sections":[at(square.clone(),0.),at(square.clone(),2.)]}));
    close(same.volume(), 2., 1e-12);
    assert_eq!((names(&same), same.triangles.len()), (vec!["bottom", "side.0", "side.1", "side.2", "side.3", "top"], 12));
    // Corners pair with corners even where the sides change length.
    let turned = make(json!({"op":"loft","sections":[at(json!({"kind":"rect","size":[2.,1.]}),0.),at(json!({"kind":"rect","size":[1.,2.]}),1.)]}));
    assert_eq!(turned.points.len(), 8);
    // Circles of different sizes share one count.
    let bottle = make(json!({"op":"loft","sections":[at(json!({"kind":"circle","radius":0.3}),0.),at(json!({"kind":"circle","radius":0.02}),1.)]}));
    assert_eq!((bottle.points.len(), names(&bottle).len()), (96, 3));
    close(bottle.volume(), PI / 3. * (0.09 + 0.006 + 0.0004), 0.01);
    // A square turns into a circle, and keeps all four of its corners.
    let duct = make(json!({"op":"loft","sections":[at(square.clone(),0.),at(json!({"kind":"circle","radius":0.5}),1.)]}));
    for c in [[-0.5, 0., -0.5], [0.5, 0., 0.5]] {
        assert!(duct.points.iter().any(|p| p.distance(DVec3::from(c)) < 1e-9));
    }
    assert_eq!(names(&duct).len(), 6);
    for axis in [DVec3::X, DVec3::Z] {
        mirrored(&duct, axis);
    }
    assert!(worst_shape(&duct) < 60., "{}", worst_shape(&duct));
    // Down is the same solid as up, and `top` is still the upper end.
    let down = make(json!({"op":"loft","sections":[at(json!({"kind":"circle","radius":0.5}),1.),at(square.clone(),0.)]}));
    close(down.volume(), duct.volume(), 1e-9);
    assert!(facing(&down, "top").distance(DVec3::Y) < 1e-9);
    // Two corners pair up and the third meets the middle of a side. No thin
    // strip is left between.
    let odd = make(json!({"op":"loft","sections":[at(json!({"kind":"ngon","sides":3,"radius":0.5}),0.),at(square.clone(),1.)]}));
    assert_eq!((odd.points.len(), worst_shape(&odd) < 8.), (10, true), "{}", worst_shape(&odd));
    let left: Vec<DVec3> = odd.points.iter().filter(|p| p.x < 0.).map(|p| DVec3::new(-p.x, p.y, p.z)).collect();
    assert!(left.iter().all(|q| odd.points.iter().any(|p| p.distance(*q) < 1e-6)));
    // An outline whose middle lies outside it does not spin the skin.
    let l = json!({"kind":"polygon","points":[[-0.2,-0.2],[0.3,-0.2],[0.3,0.],[0.,0.],[0.,0.3],[-0.2,0.3]]});
    let s = make(json!({"op":"loft","sections":[at(json!({"kind":"circle","radius":0.25}),0.),at(l,1.)]}));
    for t in 0..s.triangles.len() {
        let c = s.corners(t);
        for (a, b) in [(c[0], c[1]), (c[1], c[2]), (c[2], c[0])].into_iter().filter(|(a, b)| a.y != b.y) {
            let turn = glam::DVec2::new(a.x, a.z).angle_to(glam::DVec2::new(b.x, b.z)).abs();
            assert!(a.x.hypot(a.z).min(b.x.hypot(b.z)) < 0.05 || turn < 1., "{a} to {b} turns {turn}");
        }
    }
    let tip = make(json!({"op":"loft","sections":[at(square.clone(),0.),{"profile":square,"at":[0.,1.,0.],"scale":0.}]}));
    close(tip.volume(), 1. / 3., 1e-12);
    let pipe = json!({"kind":"polygon","points":[[-1.,-1.],[1.,-1.],[1.,1.],[-1.,1.]],"holes":[[[-0.5,-0.5],[0.5,-0.5],[0.5,0.5],[-0.5,0.5]]]});
    let hollow = make(json!({"op":"loft","sections":[at(pipe.clone(),0.),{"profile":pipe,"at":[0.,1.,0.],"scale":0.5}]}));
    close(hollow.volume(), 3. * (1. + 0.5 + 0.25) / 3., 1e-9);
}

#[test]
fn smooth_lofts_curve_without_overshoot() {
    let ring = |r: f64, y: f64| json!({"profile":{"kind":"circle","radius":r,"segments":32},"at":[0.,y,0.]});
    let list = json!([ring(0.2, 0.), ring(0.2, 0.5), ring(0.05, 0.7), ring(0.05, 1.)]);
    let hard = make(json!({"op":"loft","sections":list}));
    let soft = make(json!({"op":"loft","sections":list,"smooth":true}));
    assert_eq!(names(&soft), ["bottom", "side", "top"]);
    assert_eq!(names(&hard), ["bottom", "side.0", "side.1", "side.2", "top"]);
    for p in &soft.points {
        let r = p.x.hypot(p.z);
        assert!((0.05 - 1e-9..=0.2 + 1e-9).contains(&r), "{p}");
        assert!(p.y > 0.5 || (r - 0.2).abs() < 1e-9, "the straight body stays straight: {p}");
    }
    assert!(soft.points.len() > hard.points.len());
    // Sections that turn along a bend.
    let bend: Vec<_> = (0..=4)
        .map(|i| f64::from(i) * 22.5)
        .map(|a| json!({"profile":{"kind":"circle","radius":0.1,"segments":32},"rotate":[0.,0.,a],"at":[a.to_radians().cos()-1.,a.to_radians().sin(),0.]}))
        .collect();
    let s = make(json!({"op":"loft","sections":bend,"smooth":true}));
    close(s.volume(), PI * 0.01 * PI / 2., 0.02);
}

#[test]
fn bad_lofts_explain_themselves() {
    let c = |r: f64, at: [f64; 3]| json!({"profile":{"kind":"circle","radius":r},"at":at});
    for (list, code) in [
        (json!([c(1., [0.; 3])]), "loft_too_short"),
        (json!([c(1., [0.; 3]), c(0.5, [0.; 3])]), "loft_flat"),
        (json!([c(1., [0.; 3]), c(1., [3., 0., 0.])]), "loft_flat"),
        (json!([c(1., [0.; 3]), c(1., [0., 1., 0.]), c(1., [0., 0.5, 0.])]), "loft_crosses"),
        (json!([c(1., [0.; 3]), {"profile":{"kind":"circle","radius":1.},"at":[0.,0.5,0.],"rotate":[60.,0.,0.]}]), "loft_crosses"),
        (json!([c(1., [0.; 3]), {"profile":{"kind":"circle","radius":1.},"at":[0.,0.5,0.],"scale":-1.}]), "scale_range"),
        (json!([{"profile":{"kind":"gear","teeth":12,"radius":1.,"depth":0.2,"bore":0.3},"at":[0.,0.,0.]}, c(1., [0., 1., 0.])]), "loft_outlines_differ"),
    ] {
        let e = fault(json!({"op":"loft","sections":list}));
        assert_eq!(e.code, code, "{e}");
    }
}

#[test]
fn a_mesh_is_closed_and_wound_for_you() {
    let points = json!([[0.,0.,0.],[1.,0.,0.],[1.,1.,0.],[0.,1.,0.],[0.,0.,1.],[1.,0.,1.],[1.,1.,1.],[0.,1.,1.]]);
    let right = json!([[0,3,2,1],[4,5,6,7],[0,1,5,4],[3,7,6,2],[0,4,7,3],[1,2,6,5]]);
    let s = make(json!({"op":"mesh","points":points,"faces":right}));
    close(s.volume(), 1., 1e-12);
    assert_eq!((names(&s), s.surfaces[0].kind), (vec!["body"], SurfaceKind::Free));
    let named = make(json!({"op":"mesh","points":points,"faces":right,"names":["back","front","low","high","end","end"]}));
    assert_eq!((kind(&named, "back"), kind(&named, "end")), (SurfaceKind::Flat, SurfaceKind::Free));
    // Some faces the wrong way round, and then all of them.
    for faces in [json!([[0,1,2,3],[4,5,6,7],[4,5,1,0],[3,7,6,2],[0,4,7,3],[1,2,6,5]]), json!([[1,2,3,0],[7,6,5,4],[4,5,1,0],[2,6,7,3],[3,7,4,0],[5,6,2,1]])] {
        let s = make(json!({"op":"mesh","points":points,"faces":faces}));
        close(s.volume(), 1., 1e-12);
    }
    // A concave face, and a corner written twice.
    let l = json!([[0.,0.,0.],[2.,0.,0.],[2.,1.,0.],[1.,1.,0.],[1.,2.,0.],[0.,2.,0.],[0.,0.,1.],[2.,0.,1.],[2.,1.,1.],[1.,1.,1.],[1.,2.,1.],[0.,2.,1.],[0.,0.,0.]]);
    let s = make(json!({"op":"mesh","points":l,"faces":[[5,4,3,2,1,12],[6,7,8,9,10,11],[0,1,7,6],[1,2,8,7],[2,3,9,8],[3,4,10,9],[4,5,11,10],[5,12,6,11]]}));
    close(s.volume(), 3., 1e-12);
    for (faces, code) in [
        (json!([[0,3,2,1],[4,5,6,7],[0,1,5,4],[3,7,6,2],[0,4,7,3]]), "mesh_open"),
        (json!([[0,3,2,1],[4,5,6,7],[0,1,5,4],[3,7,6,2],[0,4,7,3],[1,2,6,9]]), "mesh_index"),
        (json!([[0,3,2,1],[4,5,6,7],[0,1,5,4],[3,7,6,2],[0,4,7,3],[1,2,6,5],[1,2,6,5]]), "mesh_branches"),
        (json!([[0,3,2,1],[4,5,6,7],[0,1]]), "mesh_too_small"),
        (json!([[0,3,2,1],[4,5,6,7],[0,1],[3,7,6,2]]), "mesh_face_small"),
        (json!([[0,2,3,1],[4,6,7,5],[0,2,6,4],[2,3,7,6],[3,1,5,7],[1,0,4,5]]), "mesh_face_flat"),
    ] {
        let e = fault(json!({"op":"mesh","points":points,"faces":faces}));
        assert_eq!(e.code, code, "{faces}: {e}");
    }
    assert_eq!(fault(json!({"op":"mesh","points":points,"faces":right,"names":["a","b"]})).code, "mesh_names");
}
#[test]
fn a_sword_blade_keeps_its_ridge_and_a_written_circle_stays_smooth() {
    let sides = |points: Vec<[f64; 2]>| {
        let s = make(json!({"op":"extrude","profile":{"kind":"polygon","points":points},"height":1.}));
        s.surfaces.iter().filter(|s| s.answers("side")).count()
    };
    // Ridges that turn by 27, 15 and 11 degrees, then a flat-topped blade.
    for half in [0.007, 0.004, 0.0029] {
        assert_eq!(sides(vec![[-0.03, 0.], [0., -half], [0.03, 0.], [0., half]]), 4);
    }
    assert_eq!(sides(vec![[-0.03, 0.], [-0.01, -0.003], [0.01, -0.003], [0.03, 0.], [0.01, 0.003], [-0.01, 0.003]]), 6);
    let ring = |n: u32| (0..n).map(|i| (f64::from(i) * 2. * PI / f64::from(n)).sin_cos()).map(|(y, x)| [x, y]).collect();
    assert_eq!([sides(ring(8)), sides(ring(16)), sides(ring(24)), sides(ring(64))], [8, 1, 1, 1]);
    // Half a written circle closed by a flat: the curve and the flat.
    let half = (0..=12).map(|i| (f64::from(i) * PI / 12.).sin_cos()).map(|(y, x)| [x, y]).collect();
    assert_eq!(sides(half), 2);
}
#[test]
fn a_named_edge_names_its_face_whatever_is_done_to_the_outline() {
    let line = |end: [f64; 2]| json!({"to":"line","end":end});
    let named = |name: &str, end: [f64; 2]| json!({"to":"line","end":end,"name":name});
    let square = json!({"kind":"outline","start":[0.,0.],"segments":[line([1.,0.]), named("front", [1.,1.]), line([0.,1.])]});
    // Listed clockwise, the same edge is walked the other way.
    let back = json!({"kind":"outline","start":[0.,0.],"segments":[line([0.,1.]), line([1.,1.]), named("front", [1.,0.])]});
    let extrude = |p: serde_json::Value| make(json!({"op":"extrude","profile":p,"height":1.,"axis":"y"}));
    for profile in [
        square.clone(),
        back,
        json!({"kind":"rounded","of":square,"radius":0.1}),
        json!({"kind":"offset","of":square,"by":0.1}),
        json!({"kind":"offset","of":square,"by":0.1,"round":true}),
        json!({"kind":"offset","of":square,"by":-0.1}),
        json!({"kind":"moved","of":square,"by":[2.,3.],"scale":2.}),
        json!({"kind":"union","items":[square,{"kind":"circle","radius":0.3}]}),
        json!({"kind":"cut","from":square,"tools":[{"kind":"moved","of":{"kind":"circle","radius":0.2},"by":[0.5,0.5]}]}),
        json!({"kind":"intersect","items":[square,{"kind":"rect","size":[3.,1.]}]}),
    ] {
        let s = extrude(profile.clone());
        assert!(facing(&s, "front").distance(DVec3::X) < 1e-9, "{profile}");
        assert!(s.surfaces.iter().filter(|x| x.answers("front")).count() == 1, "{profile}");
    }
    assert_eq!(names(&extrude(square.clone())), ["bottom", "front", "side.0", "side.2", "side.3", "top"]);
    // A twisted wall is divided, and still one face.
    let twisted = make(json!({"op":"extrude","profile":square,"height":1.,"twist":40.}));
    assert_eq!(names(&twisted), ["bottom", "front", "side.0", "side.2", "side.3", "top"]);
    // A notch divides the face in two, and one name finds both.
    let notched = extrude(json!({"kind":"cut","from":square,"tools":[{"kind":"moved","of":{"kind":"rect","size":[0.2,0.2]},"by":[1.,0.5]}]}));
    assert_eq!(notched.surfaces.iter().filter(|x| x.answers("front")).map(|x| x.name.as_str()).collect::<Vec<_>>(), ["front.0", "front.1"]);
    // Turned around an axis it beats the names that a lathe gives.
    let cup = json!({"kind":"outline","start":[0.,0.],"segments":[line([1.,0.]), named("rim", [1.,1.]), named("lid", [0.,1.])]});
    assert_eq!(names(&make(json!({"op":"revolve","profile":cup}))), ["bottom", "lid", "rim"]);
}
#[test]
fn a_named_edge_names_the_skin_of_a_loft() {
    // Two faces that meet at so little that they would be one.
    let section = |w: f64, name: &str| {
        json!({"kind":"outline","start":[-w,-w],"segments":[{"to":"line","end":[w,-w]},
            {"to":"line","end":[w * 1.02,0.],"name":name},{"to":"line","end":[w,w]},{"to":"line","end":[-w,w]}]})
    };
    let loft = |a: serde_json::Value, b: serde_json::Value| make(json!({"op":"loft","sections":[{"profile":a,"at":[0,0,0]},{"profile":b,"at":[0,2,0]}]}));
    let round = json!({"kind":"circle","radius":0.8});
    for s in [
        loft(section(1., "low"), section(0.5, "low")),
        // Names come from the first section that has them, over other outlines too.
        loft(section(1., "low"), round.clone()),
        loft(round, section(1., "low")),
    ] {
        let d = facing(&s, "low");
        // An outline's second coordinate is Z here.
        assert!(d.x > 0.7 && d.z < 0., "{d} {:?}", names(&s));
    }
}
#[test]
fn a_name_on_a_smooth_wall_leaves_no_crease() {
    let half = json!({"to":"arc","through":[0.,1.],"end":[-1.,0.],"name":"far"});
    let round = json!({"kind":"outline","start":[1.,0.],"segments":[half,{"to":"arc","through":[0.,-1.],"end":[1.,0.]}]});
    let s = make(json!({"op":"extrude","profile":round,"height":1.}));
    assert_eq!(names(&s), ["bottom", "far", "side.1", "top"]);
    let shaded = crate::kernel::shade::shade(&s);
    let seam: Vec<_> = (0..shaded.positions.len()).filter(|&i| (shaded.positions[i].x.abs() - 1.).abs() < 1e-6 && shaded.normals[i].y.abs() < 0.5).collect();
    assert!(!seam.is_empty() && seam.iter().all(|&i| shaded.normals[i].x.abs() > 0.999), "a crease at the seam");
}

#[test]
fn small_features_of_a_curved_shape_use_fewer_triangles() {
    // The stem is an eighth as wide as the bowl.
    let goblet = json!({"kind":"outline","start":[0.,0.],"segments":[
        {"to":"line","end":[0.4,0.]},
        {"to":"curve","controls":[[0.2,0.06],[0.06,0.1]],"end":[0.05,0.3]},
        {"to":"line","end":[0.05,0.9]},
        {"to":"curve","controls":[[0.3,0.95],[0.45,1.3]],"end":[0.38,1.9]},
        {"to":"line","end":[0.36,1.9]},
        {"to":"curve","controls":[[0.42,1.3],[0.28,0.98]],"end":[0.,0.97]}]});
    let s = make(json!({"op":"revolve","profile":goblet}));
    assert!(s.triangles.len() < 3000, "{}", s.triangles.len());
    let around = |low: f64, high: f64| {
        let ring = |p: &&DVec3| p.y > low && p.y < high && p.x.hypot(p.z) > 0.01;
        s.points.iter().filter(ring).map(|p| (libm::atan2(p.z, p.x) * 1e6).round() as i64).collect::<std::collections::BTreeSet<_>>().len()
    };
    assert!(around(0.89, 0.91) * 2 <= around(1.89, 1.91), "{} {}", around(0.89, 0.91), around(1.89, 1.91));
    // Asked for, every circle has the same count.
    let even = make(json!({"op":"revolve","profile":goblet,"segments":64}));
    close(s.volume(), even.volume(), 0.01);

    let ring = |x: f64, y: f64, z: f64| json!({"profile":{"kind":"ellipse","radii":[x,y]},"at":[0.,z,0.]});
    let hull = make(json!({"op":"loft","smooth":true,"sections":[
        ring(0.05, 0.02, 0.), ring(0.45, 0.22, 0.8), ring(0.6, 0.3, 1.7), ring(0.42, 0.25, 2.7)]}));
    assert!(hull.triangles.len() < 1500, "{}", hull.triangles.len());
}

#[test]
fn a_turned_ball_stays_near_the_true_one() {
    let half = json!({"kind":"outline","start":[0.,-0.5],"segments":[{"to":"arc","through":[0.5,0.],"end":[0.,0.5]}]});
    let s = make(json!({"op":"revolve","profile":half}));
    let far = (0..s.triangles.len())
        .map(|t| (0.5 - s.corners(t).iter().sum::<DVec3>().length() / 3.).abs())
        .fold(0., f64::max);
    // Two curves cross at each point, and each may leave 0.25% of the radius.
    assert!(far < 0.5 * 0.0025 * 2., "{far}");
}

/// A cord 3 mm thick with a turn every centimetre.
#[test]
fn a_thin_twisted_cord_is_cheap_and_its_steps_can_be_chosen() {
    let cord = |more: serde_json::Value| {
        let mut op = json!({"op":"sweep","profile":{"kind":"star","outer":0.0015,"inner":0.0011,"points":3},"path":{"kind":"line","points":[[0.,0.,0.],[0.,0.2,0.]]},"twist":7200.});
        op.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        make(op).triangles.len()
    };
    let (usual, few) = (cord(json!({})), cord(json!({"segments":6})));
    assert!(usual < 4_000 && few * 3 < usual * 2, "{usual} {few}");
}
