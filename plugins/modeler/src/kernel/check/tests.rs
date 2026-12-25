//! Whole models with known mistakes, and the same models without them. The
//! clean ones matter most: they must stay silent.
use super::{fixtures::*, *};
use crate::kernel::{
    doc::{Doc, JointKind},
    model::{Clip, Key, Part, Target, Track},
};
use glam::DVec3;
use std::sync::Arc;

fn report(parts: Vec<Part>) -> Report {
    check(&model(parts), &Doc::default())
}
fn show(r: &Report) -> String {
    r.findings.iter().map(|f| format!("\n  {:?} {}: {}\n      fix: {} {:?} {:?}", f.level, f.code, f.message, f.fix, f.at, f.pose)).collect()
}
fn clean(parts: Vec<Part>) {
    let r = report(parts);
    assert!(r.ok && r.findings.is_empty(), "{}", show(&r));
}
/// The only finding, or the first when `more` are allowed.
fn only(parts: Vec<Part>, code: &str) -> Finding {
    let r = report(parts);
    println!("{}", show(&r));
    assert!(r.findings.len() == 1 && r.findings[0].code == code, "wanted {code} alone, got{}", show(&r));
    r.findings[0].clone()
}
fn under(mut p: Part, parent: usize) -> Part {
    p.parent = Some(parent);
    p
}

fn table(short: f64) -> Vec<Part> {
    let mut parts = vec![part("top", block([1.2, 0.04, 0.7], [0., 0.72, 0.]))];
    for (i, (x, z)) in [(-0.55, -0.3), (0.55, -0.3), (-0.55, 0.3), (0.55, 0.3)].into_iter().enumerate() {
        let cut = if i == 2 { short } else { 0. };
        parts.push(under(part(&format!("leg.{i}"), block([0.05, 0.7 - cut, 0.05], [x, 0.35 - cut / 2., z])), 0));
    }
    parts
}

#[test]
fn a_sound_table_is_silent() {
    clean(table(0.));
}
#[test]
fn one_short_leg_stands_out() {
    let f = only(table(0.004), "floating_part");
    assert!(f.message.contains("`leg.2` floats"), "{}", f.message);
    // Held by a rail, it no longer floats but still misses the top.
    let mut parts = table(0.004);
    parts.push(under(part("rail", block([0.03, 0.03, 0.55], [-0.55, 0.3, 0.])), 0));
    let f = only(parts, "uneven_contact");
    assert!(f.message.contains("`leg.2` misses `top` by 4 mm"), "{}", f.message);
    assert!(f.fix.contains("[0, 0.004, 0]"), "{}", f.fix);
}
#[test]
fn a_gap_too_small_to_see_is_named() {
    let mut parts = table(0.);
    parts.push(under(part("knob", block([0.04; 3], [0., 0.7632, 0.])), 0));
    let f = only(parts, "floating_part");
    assert_eq!(f.level, Level::Problem);
    assert!(f.message.contains("`top`, 3.2 mm away"), "{}", f.message);
    assert!(f.fix.contains("[0, -0.0032, 0]"), "{}", f.fix);
    assert_eq!(f.parts, ["knob", "top"]);
}
#[test]
fn a_family_of_floaters_is_one_line() {
    let mut parts = table(0.);
    for i in 0..6 {
        parts.push(under(part(&format!("bolt.{i}"), rod(0.01, 0.02, 12, [i as f64 * 0.1 - 0.25, 0.755, 0.])), 0));
    }
    let f = only(parts, "floating_part");
    assert!(f.message.contains("and 2 more") && f.message.contains("5 mm away"), "{}", f.message);
}
#[test]
fn touches_accepts_a_gap() {
    let mut parts = table(0.);
    let mut knob = under(part("knob", block([0.04; 3], [0., 0.8, 0.])), 0);
    knob.touches = vec!["top".into()];
    parts.push(knob);
    clean(parts);
}
#[test]
fn a_roller_rests_on_its_facets() {
    // The lowest facet of a coarse cylinder is flat and hangs above the table.
    let r = 0.05;
    let roller = laid(rod(r, 0.3, 14, [0.; 3]), DVec3::X);
    let mut roller = part("roller", roller);
    roller.origin = DVec3::new(0., 0.74 + r, 0.);
    let mut parts = table(0.);
    parts.push(under(roller, 0));
    clean(parts);
}
#[test]
fn a_piece_that_misses_its_own_part_is_found() {
    let mut parts = table(0.);
    let trim = both(block([1.2, 0.02, 0.02], [0., 0.75, 0.3]), &block([1.2, 0.02, 0.02], [0., 0.756, -0.3]));
    parts.push(under(part("trim", trim), 0));
    let f = only(parts, "loose_pieces");
    assert!(f.message.contains("1 of the 2") && f.message.contains("6 mm"), "{}", f.message);
}
/// All of them at once, with where they are, and a nut is no crumb.
#[test]
fn every_loose_piece_is_told_by_size_and_place() {
    let mut parts = table(0.);
    let nuts = (0..5).fold(block([1.2, 0.02, 0.6], [0., 0.75, 0.]), |all, i| {
        both(all, &block([0.01 + f64::from(i) * 1e-3; 3], [f64::from(i) * 0.1 - 0.2, 0.78, 0.]))
    });
    parts.push(under(part("trim", nuts), 0));
    let f = only(parts, "loose_pieces");
    assert!(f.message.contains("5 of the 6") && f.message.contains("at [0.2, 0.78, 0]") && f.message.contains("and 1 smaller"), "{}", f.message);
    assert!(f.fix.starts_with("Move one of them by"), "{}", f.fix);
}

#[test]
fn a_loose_piece_is_not_excused_by_the_arm_it_carries() {
    // A fork over a foot, and an arm whose pin runs through the fork.
    let lamp = |gap: f64| {
        let foot = block([0.2, 0.04, 0.2], [0., 0.02, 0.]);
        let cheek = |x: f64| block([0.006, 0.06, 0.02], [x, 0.075 + gap, 0.]);
        let web = block([0.046, 0.01, 0.02], [0., 0.045 + gap, 0.]);
        let base = both(both(foot, &web), &both(cheek(-0.02), &cheek(0.02)));
        let y = 0.09 + gap;
        let pin = laid(rod(0.005, 0.06, 24, [0.; 3]), DVec3::X);
        let mut pin = both(pin, &block([0.01, 0.3, 0.01], [0., 0.15, 0.]));
        pin.transform(glam::DAffine3::from_translation(DVec3::Y * y));
        let mut arm = jointed("arm", pin, JointKind::Hinge, DVec3::X, [0., y, 0.], [-30., 30.]);
        arm.touches = vec!["base".into()];
        vec![part("base", base), arm]
    };
    clean(lamp(0.));
    let f = only(lamp(0.003), "loose_pieces");
    assert!(f.message.contains("3 of the 4") && f.message.contains("the rest of it is 3 mm"), "{}", f.message);
    assert_eq!(f.parts, ["base"]);
}
#[test]
fn separate_pieces_that_something_holds_are_fine() {
    let mut parts = table(0.);
    let caps = both(block([0.05, 0.01, 0.05], [-0.5, 0.745, 0.]), &block([0.05, 0.01, 0.05], [0.5, 0.745, 0.]));
    parts.push(under(part("caps", caps), 0));
    clean(parts);
    // Two wheels in one turning part, both on the axle of the body.
    let axle = laid(rod(0.02, 1.2, 24, [0.; 3]), DVec3::X);
    let mut body = both(axle, &block([0.8, 0.1, 0.4], [0., 0.06, 0.]));
    body.transform(glam::DAffine3::from_translation(DVec3::Y * 0.2));
    let wheel = |x: f64| {
        let mut w = laid(pipe(0.2, 0.0205, 0.05, 48, [0.; 3]), DVec3::X);
        w.transform(glam::DAffine3::from_translation(DVec3::new(x, 0.2, 0.)));
        w
    };
    let mut wheels = jointed("wheels", both(wheel(-0.5), &wheel(0.5)), JointKind::Spin, DVec3::X, [0., 0.2, 0.], [0., 0.]);
    wheels.joint.as_mut().unwrap().limits = None;
    let r = report(vec![part("body", body), wheels]);
    assert!(r.findings.iter().all(|f| f.code != "loose_pieces"), "{}", show(&r));
}
#[test]
fn a_hasp_that_rests_on_the_body_does_not_belong_to_the_lid() {
    let chest = |gap: f64| {
        let lid = both(block([1., 0.1, 0.6], [0., 0.55, 0.]), &block([0.1, 0.16, 0.02], [0., 0.5, -0.31 - gap]));
        let body = both(block([1., 0.5, 0.6], [0., 0.25, 0.]), &block([0.1, 0.05, 0.03], [0., 0.44, -0.315]));
        vec![part("body", body), jointed("lid", lid, JointKind::Hinge, DVec3::X, [0., 0.5, 0.3], [-100., 0.])]
    };
    let loose = |gap| report(chest(gap)).findings.into_iter().find(|f| f.code == "loose_pieces");
    assert!(loose(0.).is_none());
    let f = loose(0.0014).unwrap();
    assert!(f.parts == ["lid"] && f.message.contains("1.4 mm"), "{}", f.message);
}
/// Recipe text, all the way to findings.
fn cooked(text: &str) -> Report {
    let run = crate::kernel::recipe::program(text, &Default::default()).unwrap_or_else(|e| panic!("{e:?}"));
    let (model, _) = crate::kernel::eval::evaluate(&run.doc, &mut Default::default()).unwrap_or_else(|e| panic!("{e:?}"));
    check(&model, &run.doc)
}
#[test]
fn snapped_shapes_touch_and_gaps_are_what_they_say() {
    let on = |how: &str| {
        cooked(&format!(
            "const base = part(\"base\", sphere(0.2).scale({{ y: 0.5 }}).on([0, 0, 0]))
             part(\"dish\", torus({{ radius: 0.08, tube: 0.015 }}).on(base{how}), {{ parent: base }})"
        ))
    };
    let codes = |r: &Report| r.findings.iter().map(|f| f.code.clone()).filter(|c| c != "tips_over").collect::<Vec<_>>();
    assert!(codes(&on("")).is_empty(), "{}", show(&on("")));
    // A sunk snap declares itself, so it is no overlap.
    assert!(codes(&on(", { gap: -mm(4) }")).is_empty(), "{}", show(&on(", { gap: -mm(4) }")));
    let apart = on(", { gap: mm(3) }");
    // 3 mm straight up is a little less across to the sloping shoulder.
    assert!(codes(&apart) == ["floating_part"] && apart.findings[0].message.contains("2.42 mm"), "{}", show(&apart));
    // The same inside one part.
    let one = |how: &str| {
        cooked(&format!(
            "const ball = sphere(0.2).on([0, 0, 0])
             part(\"post\", [ball, cylinder({{ radius: 0.05, height: 0.1 }}).against(ball, \"right\"{how}), box(0.1, 0.1, 0.1).on(ball)])"
        ))
    };
    assert!(codes(&one("")).is_empty(), "{}", show(&one("")));
    assert_eq!(codes(&one(", { gap: mm(3) }")), ["loose_pieces"]);
}

#[test]
fn overlap_tells_a_sunk_leg_from_a_misplaced_one() {
    let mut parts = table(0.);
    parts.push(under(part("vase", rod(0.05, 0.2, 24, [0., 0.835, 0.])), 0));
    let f = only(parts.clone(), "parts_overlap");
    assert!(f.level == Level::Note && f.message.contains("5 mm"), "{}", f.message);
    parts[5] = under(part("vase", rod(0.05, 0.2, 24, [0., 0.75, 0.])), 0);
    let f = only(parts.clone(), "parts_overlap");
    assert_eq!(f.level, Level::Note);
    parts[5] = under(part("vase", rod(0.05, 0.1, 24, [0., 0.735, 0.])), 0);
    let f = only(parts.clone(), "parts_overlap");
    assert!(f.level == Level::Warning && f.message.contains("cm\u{b3}"), "{}", f.message);
    parts[5].touches = vec!["top".into()];
    clean(parts);
}
#[test]
fn a_buried_part_is_hidden() {
    let parts = vec![part("body", block([1.; 3], [0., 0.5, 0.])), under(part("core", block([0.2; 3], [0., 0.5, 0.])), 0)];
    let r = report(parts);
    let codes: Vec<&str> = r.findings.iter().map(|f| f.code.as_str()).collect();
    assert_eq!(codes, ["parts_overlap", "hidden_part"], "{}", show(&r));
}
#[test]
fn flush_faces_flicker_only_where_they_show() {
    // An inlay level with the table top, listed as intended.
    let mut parts = table(0.);
    let mut inlay = under(part("inlay", block([0.3, 0.01, 0.3], [0., 0.735, 0.])), 0);
    inlay.touches = vec!["top".into()];
    inlay.material = Some(1);
    parts.push(inlay);
    let f = only(parts.clone(), "flickering_faces");
    assert!(f.message.contains("900 cm\u{b2}") && f.fix.contains("along y"), "{} {}", f.message, f.fix);
    // Covered by a mat, nobody sees it.
    parts.push(under(part("mat", block([0.5, 0.01, 0.5], [0., 0.745, 0.])), 0));
    let r = report(parts);
    assert!(!r.findings.iter().any(|f| f.code == "flickering_faces"), "{}", show(&r));
}

/// A frame with a door that turns about the edge at -X and opens toward -Z.
fn door(limits: [f64; 2]) -> Vec<Part> {
    let mut frame = block([0.1, 2.1, 0.12], [-0.455, 1.05, 0.04]);
    frame.append(&block([0.1, 2.1, 0.12], [0.455, 1.05, 0.04]));
    frame.append(&block([0.81, 0.1, 0.12], [0., 2.05, 0.04]));
    // The stop the door closes against.
    frame.append(&block([0.02, 2., 0.02], [0.395, 1., 0.04]));
    let door = jointed("door", block([0.8, 1.99, 0.04], [0., 1.0, 0.]), JointKind::Hinge, DVec3::Y, [-0.4, 0., -0.02], limits);
    let mut handle = under(part("handle", block([0.12, 0.02, 0.05], [0.7, 1., -0.025])), 1);
    handle.solid = std::sync::Arc::new(block([0.12, 0.02, 0.05], [0.7, 1., -0.025]));
    vec![part("frame", frame), door, handle]
}
#[test]
fn a_door_in_its_frame_is_silent() {
    clean(door([0., 120.]));
}
#[test]
fn a_door_that_opens_through_its_stop_is_caught() {
    let f = only(door([-90., 0.]), "joint_collision");
    assert_eq!(f.level, Level::Problem);
    assert!(f.message.contains("`door`") && f.message.contains("`frame`"), "{}", f.message);
    assert!(f.pose["door"] < 0. && f.pose["door"] > -5., "{:?}", f.pose);
    assert!(f.fix.contains("other way"), "{}", f.fix);
}
#[test]
fn a_swing_into_a_post_gives_the_limit_that_works() {
    let mut parts = door([0., 120.]);
    // Beside the frame, in the way of the open door's outer edge.
    parts.push(under(part("post", block([0.1, 2.1, 0.1], [-0.65, 1.05, -0.75])), 0));
    parts.push(under(part("floor", block([3., 0.1, 3.], [0., -0.05, 0.])), 0));
    let r = report(parts);
    let f = r.findings.iter().find(|f| f.code == "joint_collision").unwrap_or_else(|| panic!("{}", show(&r)));
    println!("{}", show(&r));
    // By hand: the front face of the open door reaches the corner at
    // (-0.6, -0.7), which is (-0.2, -0.68) from the pivot, 0.709 m out.
    assert!((100. ..108.).contains(&f.pose["door"]), "{f:?}");
    let limit = f.pose["door"].floor();
    assert!(f.fix.contains(&format!("[0, {limit}]")), "{}", f.fix);
}
#[test]
fn a_drawer_slides_free_until_its_back_hits() {
    let cabinet = |back: f64| {
        let mut s = block([0.02, 0.4, 0.5], [-0.21, 0.2, 0.]);
        s.append(&block([0.02, 0.4, 0.5], [0.21, 0.2, 0.]));
        s.append(&block([0.4, 0.02, 0.5], [0., 0.01, 0.]));
        s.append(&block([0.4, 0.02, 0.5], [0., 0.39, 0.]));
        s.append(&block([0.4, 0.36, 0.02], [0., 0.2, 0.24]));
        let drawer = block([0.396, 0.15, 0.46], [0., 0.1, -0.02]);
        let drawer = jointed("drawer", drawer, JointKind::Slider, DVec3::NEG_Z, [0.; 3], [back, 0.4]);
        vec![part("cabinet", s), drawer]
    };
    clean(cabinet(0.));
    let f = only(cabinet(-0.1), "joint_collision");
    // 20 mm of room behind it.
    assert!((f.pose["drawer"] + 0.02).abs() < 2e-3 && f.fix.contains("0.4]"), "{f:?}");
}
#[test]
fn a_barrel_may_recoil_into_a_solid_gun() {
    let gun = |back: f64| {
        let barrel = laid(rod(0.03, 1., 24, [0.; 3]), DVec3::Z);
        let mut barrel = jointed("barrel", barrel, JointKind::Slider, DVec3::Z, [0.; 3], [-0.05, 0.14]);
        barrel.touches = vec!["gun".into()];
        // The barrel's end is 30 mm inside, and the gun goes on behind it.
        let housing = block([0.3, 0.3, back + 0.03], [0., 0., 0.5 - 0.03 + (back + 0.03) / 2.]);
        let foot = block([0.3, 0.01, 1.5], [0., -0.155, 0.]);
        vec![part("gun", both(housing, &foot)), barrel]
    };
    let codes = |parts| report(parts).findings.into_iter().map(|f| f.code).filter(|c| c.contains("collision")).collect::<Vec<_>>();
    assert!(codes(gun(0.4)).is_empty(), "{}", show(&report(gun(0.4))));
    // With 100 mm behind, its end comes out at the back.
    assert_eq!(codes(gun(0.1)), ["joint_collision"]);
}
#[test]
fn wheels_and_fans_turn_in_peace() {
    let mut parts = vec![part("chassis", block([0.5, 0.1, 1.], [0., 0.2, 0.]))];
    for (i, z) in [-0.35, 0.35].into_iter().enumerate() {
        parts.push(under(part(&format!("axle.{i}"), laid_at(0.01, 0.7, DVec3::new(0., 0.15 - 0.01, z))), 0));
        for (side, x) in [("left", -0.32), ("right", 0.32)] {
            let mut tyre = pipe(0.14, 0.012, 0.05, 32, [0.; 3]);
            tyre = laid(tyre, DVec3::X);
            tyre.transform(glam::DAffine3::from_translation(DVec3::new(x, 0.14, z)));
            let mut wheel = jointed(&format!("wheel.{i}.{side}"), tyre, JointKind::Spin, DVec3::X, [x, 0.14, z], [0., 0.]);
            if let Some(j) = &mut wheel.joint {
                j.limits = None;
            }
            parts.push(wheel);
        }
    }
    clean(parts);
}
fn laid_at(radius: f64, length: f64, at: DVec3) -> crate::kernel::Solid {
    let mut s = laid(rod(radius, length, 24, [0.; 3]), DVec3::X);
    s.transform(glam::DAffine3::from_translation(at));
    s
}
#[test]
fn a_blade_too_long_for_its_cage_is_caught() {
    let fan = |length: f64| {
        let cage = pipe(0.2, 0.19, 0.1, 64, [0., 0.05, 0.]);
        let mut hold = cage;
        hold.append(&block([0.385, 0.01, 0.02], [0., 0.005, 0.]));
        hold.append(&block([0.02, 0.1, 0.03], [0., 0.05, 0.18]));
        let mut blades = rod(0.03, 0.02, 24, [0., 0.06, 0.]);
        blades.append(&rod(0.008, 0.04, 16, [0., 0.03, 0.]));
        for side in [-1., 1.] {
            blades.append(&block([length, 0.005, 0.04], [side * (length / 2. + 0.025), 0.06, 0.]));
        }
        let mut b = jointed("blades", blades, JointKind::Spin, DVec3::Y, [0.; 3], [0., 0.]);
        if let Some(j) = &mut b.joint {
            j.limits = None;
        }
        vec![part("cage", hold), b]
    };
    clean(fan(0.13));
    let f = only(fan(0.15), "joint_collision");
    assert!((75. ..85.).contains(&f.pose["blades"]) && f.message.contains("10 mm deep") && f.fix.contains("whole turn"), "{f:?}");
}
#[test]
fn a_thin_pole_is_not_skipped() {
    // An arm sweeping past a 4 mm wire between two samples of a coarse sweep.
    let mut base = block([0.2, 0.1, 0.2], [0., 0.05, 0.]);
    base.append(&rod(0.002, 1., 8, [0.9, 0.51, 0.9]));
    base.append(&block([3., 0.01, 3.], [0., 0.005, 0.]));
    let arm = jointed("arm", block([1.6, 0.004, 0.004], [0.8, 0.102, 0.]), JointKind::Hinge, DVec3::Y, [0., 0.1, 0.], [-170., 0.]);
    let f = only(vec![part("base", base), arm], "joint_collision");
    assert!((f.pose["arm"] + 45.).abs() < 0.5, "{f:?}");
}
#[test]
fn two_doors_that_only_meet_together_are_found() {
    let leaf = |name: &str, x: f64, limits| {
        jointed(name, block([0.55, 1., 0.03], [x * 0.5, 0.55, 0.]), JointKind::Hinge, DVec3::Y, [x, 0., 0.], limits)
    };
    // Closed leaves would overlap, so they rest open and swing shut past 90.
    let turned = |name: &str, x: f64, limits: [f64; 2]| {
        let mut p = leaf(name, x, limits);
        let mut s = block([0.03, 1., 0.55], [0., 0.55, -0.275]);
        s.transform(glam::DAffine3::IDENTITY);
        p.solid = std::sync::Arc::new(s);
        p
    };
    let floor = both(block([1.4, 0.05, 1.4], [0., 0.025, 0.]), &block([1.4, 0.05, 0.1], [0., 1.075, 0.]));
    let floor = both(floor, &block([0.03, 1.05, 0.05], [-0.65, 0.55, 0.]));
    let parts = vec![
        part("frame", floor),
        turned("left", -0.5, [-90., 0.]),
        turned("right", 0.5, [0., 90.]),
    ];
    let r = report(parts);
    println!("{}", show(&r));
    let f = r.findings.iter().find(|f| f.code == "joints_collide").unwrap_or_else(|| panic!("{}", show(&r)));
    assert!(f.pose.len() == 2 && f.pose["left"] < -40. && f.pose["right"] > 40., "{f:?}");
}
#[test]
fn a_collision_that_needs_three_joints_is_found_with_its_pose() {
    // Sliders along X, Y and Z carry a small block to a far corner, where one
    // stands that no two of them reach.
    let slide = |name: &str, axis: DVec3, parent: usize| Part {
        parent: Some(parent),
        ..jointed(name, block([0.02; 3], [0.; 3]), JointKind::Slider, axis, [0.; 3], [0., 1.])
    };
    let mut parts = vec![part("base", block([0.3; 3], [0.95, 0.95, 0.95])), slide("x", DVec3::X, 0), slide("y", DVec3::Y, 1), slide("z", DVec3::Z, 2)];
    parts[3].solid = Arc::new(block([0.2; 3], [0.; 3]));
    let r = report(parts.clone());
    let f = r.findings.iter().find(|f| f.code == "joints_collide").unwrap_or_else(|| panic!("{}", show(&r)));
    assert_eq!(f.pose.len(), 3, "{f:?}");
    assert!(f.pose.values().all(|x| (0.6..=1.).contains(x)), "{f:?}");
    assert!(f.message.contains("runs into `base`") || f.message.contains("runs into `z`"), "{f:?}");
    assert_eq!(report(parts.clone()), r, "the same poses every time");
    // Out of reach of all three.
    parts[0].solid = Arc::new(block([0.3; 3], [1.4, 1.4, 1.4]));
    assert!(!report(parts).findings.iter().any(|f| f.code == "joints_collide"));
}
#[test]
fn keys_past_a_joints_limits_are_reported() {
    let doc = |keys: serde_json::Value, joint: serde_json::Value| -> Doc {
        serde_json::from_value(serde_json::json!({
            "version": 1, "nodes": [], "materials": [],
            "parts": [{ "name": "lid", "node": 0, "joint": joint }],
            "clips": [{ "name": "open", "seconds": 1., "tracks": [{ "part": "lid", "keys": keys }] }]
        }))
        .unwrap()
    };
    let hinge = || serde_json::json!({ "kind": "hinge", "axis": [1., 0., 0.], "pivot": { "at": "back" }, "limits": [0., 110.] });
    let ask = |keys, joint| {
        let m = model(vec![part("lid", block([1.; 3], [0., 0.5, 0.]))]);
        check(&m, &doc(keys, joint)).findings.into_iter().filter(|f| f.code == "clip_past_limits").collect::<Vec<_>>()
    };
    let key = |v: serde_json::Value| serde_json::json!([{ "time": 0., "value": 0. }, v]);
    let f = ask(key(serde_json::json!({ "time": 0.5, "value": 130. })), hinge());
    assert_eq!(f.len(), 1);
    assert!(f[0].message.contains("130\u{b0} at 0.5 s") && f[0].message.contains("stops at 110\u{b0}"), "{f:?}");
    assert!(f[0].fix.contains("[0, 130]") && f[0].pose["lid"] == 130., "{f:?}");
    // Free turns count about the joint's axis. Others are not its business.
    let f = ask(key(serde_json::json!({ "time": 1., "rotate": [-20., 0., 0.] })), hinge());
    assert!(f.len() == 1 && f[0].message.contains("-20\u{b0}"), "{f:?}");
    assert!(ask(key(serde_json::json!({ "time": 1., "rotate": [0., 30., 0.] })), hinge()).is_empty());
    assert!(ask(key(serde_json::json!({ "time": 1., "value": 110. })), hinge()).is_empty());
    let slider = serde_json::json!({ "kind": "slider", "axis": [0., 0., -1.], "pivot": { "at": "back" }, "limits": [0., 0.3] });
    let f = ask(key(serde_json::json!({ "time": 1., "moveBy": [0., 0., -0.4] })), slider);
    assert!(f.len() == 1 && f[0].message.contains("400 mm") && f[0].message.contains("300 mm"), "{f:?}");
    // A ball leans as far one way as the other, by its value or by a turn.
    let ball = || serde_json::json!({ "kind": "ball", "axis": [0., 1., 0.], "pivot": { "at": "bottom" }, "limits": [-6., 6.] });
    for (inside, outside) in [("value", serde_json::json!(-6)), ("rotate", serde_json::json!([0, 0, -6]))].map(|(k, v)| (serde_json::json!({ "time": 1., k: v }), k)) {
        assert!(ask(key(inside), ball()).is_empty(), "{outside}");
    }
    for past in [serde_json::json!({ "time": 1., "value": -8 }), serde_json::json!({ "time": 1., "rotate": [0, 0, -8] })] {
        let f = ask(key(past), ball());
        assert!(f.len() == 1 && f[0].message.contains("8\u{b0}") && f[0].fix.contains("lean to 8"), "{f:?}");
    }
}
#[test]
fn a_part_that_only_a_clip_moves_is_told_apart_from_the_joints() {
    let ask = |joint: serde_json::Value| -> Vec<Finding> {
        let doc: Doc = serde_json::from_value(serde_json::json!({
            "version": 1, "nodes": [], "materials": [],
            "parts": [{ "name": "cap", "node": 0, "joint": joint }, { "name": "chain", "node": 0 }],
            "clips": [{ "name": "off", "seconds": 1., "tracks": [{ "part": "chain", "keys": [{ "time": 0., "moveBy": [0., 0., 0.] }, { "time": 1., "moveBy": [0., -1., 0.] }] }] }]
        }))
        .unwrap();
        let m = model(vec![part("cap", block([1.; 3], [0., 0.5, 0.])), part("chain", block([1.; 3], [0., 0.5, 0.]))]);
        check(&m, &doc).findings.into_iter().filter(|f| f.code == "clip_left_behind").collect()
    };
    let f = ask(serde_json::json!({ "kind": "spin", "axis": [0., 1., 0.], "pivot": { "at": "center" } }));
    assert!(f.len() == 1 && f[0].parts == ["chain"] && f[0].fix.contains("`chain` a joint"), "{f:?}");
    assert!(ask(serde_json::Value::Null).is_empty(), "without joints the clip plays");
}
#[test]
fn a_screw_that_climbs_into_something_is_caught() {
    let bolt = |room: f64| {
        let mut p = jointed("bolt", block([0.2, 0.2, 0.2], [0., 0.2, 0.]), JointKind::Screw, DVec3::Y, [0., 0.2, 0.], [0., 1800.]);
        // Five turns of 20 mm are 100 mm.
        p.joint.as_mut().unwrap().pitch = 0.02;
        let base = both(block([1., 0.1, 1.], [0., 0.05, 0.]), &block([0.1, 1., 1.], [-0.45, 0.6, 0.]));
        vec![part("base", both(base, &block([1., 0.1, 1.], [0., 0.35 + room, 0.]))), p]
    };
    clean(bolt(0.12));
    let r = report(bolt(0.05));
    let f = r.findings.iter().find(|f| f.code == "joint_collision").unwrap_or_else(|| panic!("{}", show(&r)));
    assert!(f.message.contains("`bolt`"), "{f:?}");
    // It cannot reach before 2.5 turns.
    assert!(f.pose["bolt"] >= 890., "{f:?}");
}
#[test]
fn a_clip_that_drives_parts_together_names_the_time() {
    let base = block([1., 0.1, 1.], [0., 0.05, 0.]);
    let key = |time: f64, y: f64| Key { time, translation: DVec3::Y * y, rotation: glam::DQuat::IDENTITY, scale: DVec3::ONE };
    let mut m = model(vec![part("base", base), under(part("lift", block([0.2, 0.1, 0.2], [0., 0.15, 0.])), 0)]);
    m.clips.push(Clip {
        name: "drop".into(),
        seconds: 1.,
        looping: false,
        tracks: vec![Track { target: Target::Part(1), keys: vec![key(0., 0.1), key(1., -0.05)] }],
    });
    let r = check(&m, &Doc::default());
    assert_eq!(r.findings.len(), 1, "{}", show(&r));
    assert!(r.findings[0].message.contains("At 0.708 s of clip `drop`"), "{}", show(&r));
}

#[test]
fn sizes_reveal_their_unit() {
    let ask = |size: [f64; 3], want: [f64; 3]| {
        let mut doc = Doc::default();
        doc.budget.size = Some(want);
        check(&model(vec![part("box", block(size, [0., size[1] / 2., 0.]))]), &doc).findings
    };
    assert!(ask([1., 2., 0.5], [1.05, 1.9, 0.5]).is_empty());
    let f = ask([1000., 2000., 500.], [1., 2., 0.5]);
    assert!(f[0].code == "wrong_units" && f[0].message.contains("millimetres"), "{f:?}");
    let f = ask([0.5, 2., 1.], [1., 2., 0.5]);
    assert!(f[0].code == "wrong_axis" && f[0].message.contains("x and z"), "{f:?}");
    let f = ask([1., 3., 0.5], [1., 2., 0.5]);
    assert!(f[0].code == "wrong_size" && f[0].message.contains("Height (y) is 1.5 times"), "{f:?}");
    assert!(!f[0].fix.contains("missing"), "{f:?}");
    // Only the wheels of a truck so far.
    let f = ask([1.9, 0.7, 3.2], [2., 6., 5.]);
    assert!(f[0].level == Level::Warning && f[0].fix.contains("parts are still missing"), "{f:?}");
    let f = ask([1.9, 60., 3.2], [2., 6., 5.]);
    assert!(f[0].level == Level::Problem, "{f:?}");
}
#[test]
fn standing_and_balance() {
    let f = only(vec![part("box", block([1.; 3], [0.; 3]))], "off_ground");
    assert!(f.message.contains("centred") && f.fix.contains("[0, 0.5, 0]"), "{f:?}");
    let mut crane = block([0.2, 1., 0.2], [0., 0.5, 0.]);
    crane = both(crane, &block([2., 0.2, 0.2], [0.9, 1.1, 0.]));
    let f = only(vec![part("crane", crane)], "tips_over");
    assert!(f.message.contains("+X"), "{f:?}");
    // Something that is held or mounted need not stand.
    let held = |parts: Vec<Part>, held: Option<bool>| {
        let mut doc = Doc::default();
        doc.budget.held = held;
        check(&model(parts), &doc).findings.len()
    };
    let crane = || vec![part("crane", both(block([0.2, 1., 0.2], [0., 0.5, 0.]), &block([2., 0.2, 0.2], [0.9, 1.1, 0.])))];
    let high = || vec![part("lamp", block([1.; 3], [0., 3., 0.]))];
    assert_eq!([held(crane(), None), held(high(), None), held(crane(), Some(true)), held(high(), Some(true))], [1, 1, 0, 0]);
}
#[test]
fn balance_uses_what_the_parts_weigh() {
    // A post on a small foot carries an arm, which is twice the post in size.
    let lamp = |foot: &str, arm: &str| {
        let r = cooked(&format!(
            "const steel = material(\"steel\")
             const foam = material(\"foam\")
             const post = part(\"post\", box(0.2, 1, 0.2).move([0, 0.5, 0]), {{ {foot} }})
             part(\"arm\", box(1, 0.4, 0.2).move([0.4, 1.2, 0]), {{ parent: post, {arm} }})"
        ));
        r.findings.into_iter().find(|f| f.code == "tips_over")
    };
    let f = lamp("material: foam", "material: foam").unwrap();
    assert!(f.message.contains("+X") && f.message.contains("foam 200 kg/m³"), "{f:?}");
    assert!(lamp("material: steel", "material: foam").is_none(), "a steel post holds an arm of foam");
    let f = lamp("material: foam", "material: steel").unwrap();
    assert!(f.message.contains("steel 7800"), "{f:?}");
    // A stated weight wins over the material, both ways.
    assert!(lamp("material: foam, mass: 100", "material: foam").is_none());
    let f = lamp("material: steel", "material: foam, mass: 900").unwrap();
    assert!(f.message.contains("stated for `arm`, else steel 7800"), "{f:?}");
    assert!(f.fix.contains("`mass`"), "{f:?}");
}
#[test]
fn a_right_side_that_drifted_is_named() {
    let mut parts = vec![part("body", block([1., 1., 1.], [0., 0.5, 0.]))];
    parts.push(under(part("ear_left", block([0.1; 3], [-0.55, 0.8, 0.])), 0));
    parts.push(under(part("ear_right", block([0.1; 3], [0.55, 0.792, 0.])), 0));
    let f = only(parts.clone(), "uneven_sides");
    assert!(f.message.contains("[0, -0.008, 0]") && f.fix.contains("[0, 0.008, 0]"), "{f:?}");
    parts[2] = under(part("ear_right", block([0.1; 3], [0.55, 0.8, 0.])), 0);
    clean(parts.clone());
    // An arm on one side moves the middle of the whole, not that of the ears.
    parts.push(under(part("arm", block([0.4, 0.05, 0.05], [0.7, 0.5, 0.])), 0));
    clean(parts.clone());
    // A model beside the origin has its own middle.
    parts.pop();
    for p in parts.iter_mut().filter(|p| p.parent.is_none()) {
        p.origin.x += 3.;
    }
    clean(parts);
}
#[test]
fn broken_meshes_come_first() {
    let mut open = block([1.; 3], [0., 0.5, 0.]);
    open.retain(|t, _| t != 0);
    let r = report(vec![part("open", open)]);
    assert!(!r.ok && r.findings[0].code == "part_open" && r.findings[0].message.contains("3 edges"), "{}", show(&r));
    let mut inside = block([1.; 3], [0., 0.5, 0.]);
    inside.turn();
    let r = report(vec![part("inside", inside)]);
    assert_eq!(r.findings[0].code, "part_inside_out", "{}", show(&r));
}
#[test]
fn long_lists_are_cut_short() {
    let words = ["ash", "birch", "cedar", "elm", "fir", "hazel", "iris", "jade", "kelp", "larch", "maple", "nut", "oak", "pine", "quince", "rose", "sage", "teak"];
    let mut parts = vec![part("base", block([10., 0.1, 1.], [0., 0.05, 0.]))];
    for (i, w) in words.iter().enumerate() {
        parts.push(under(part(w, block([0.1, 0.1, 0.1], [i as f64 * 0.5 - 4.5, 0.3 + i as f64 * 0.01, 0.])), 0));
    }
    let r = report(parts);
    assert_eq!(r.findings.len(), MOST);
    assert_eq!(r.findings[MOST - 1].message, "5 more findings are not listed: 5 floating_part.");
}
#[test]
fn the_same_model_gives_the_same_report() {
    let run = || serde_json::to_string(&report(door([-30., 120.]))).unwrap();
    assert_eq!(run(), run());
}

#[test]
fn budgets_name_what_is_heavy() {
    let mut doc = Doc::default();
    (doc.budget.triangles, doc.budget.materials) = (Some(100), Some(1));
    let mut disc = part("disc", rod(0.5, 0.2, 64, [0., 0.1, 0.]));
    disc.material = Some(1);
    let parts = vec![disc, under(part("knob", block([0.2; 3], [0., 0.3, 0.])), 0)];
    let r = check(&model(parts), &doc);
    let codes: Vec<&str> = r.findings.iter().map(|f| f.code.as_str()).collect();
    assert_eq!(codes, ["too_many_triangles", "too_many_materials"], "{}", show(&r));
    assert!(r.findings[0].message.contains("the round surfaces of `disc` (128, 48 %) and the flat faces of `disc` (124, 47 %).") && r.findings[0].fix.contains("`segments`"), "{}", show(&r));
}
#[test]
fn a_bore_too_close_to_the_surface_is_measured() {
    let cup = |shift: f64| {
        let mut s = pipe(0.05, 0.03, 0.1, 48, [0., 0.05, 0.]);
        s.points.iter_mut().filter(|p| p.x.hypot(p.z) < 0.04).for_each(|p| p.x += shift);
        vec![part("cup", s)]
    };
    let f = only(cup(0.0198), "thin_wall");
    assert!(f.message.contains("0.2 mm"), "{f:?}");
    clean(cup(0.));
    // Thin all over is a sheet, not a mistake.
    clean(vec![part("sheet", pipe(0.05, 0.0498, 0.1, 48, [0., 0.05, 0.]))]);
}
#[test]
fn a_ball_joint_leans_until_it_hits() {
    let arm = |lean: f64| {
        let foot = block([1., 0.2, 1.], [0., 0.1, 0.]);
        let post = block([0.1, 0.8, 0.8], [0.5, 0.6, 0.]);
        let mut knob = crate::kernel::preview::sample::sphere(0.05, 24);
        knob.transform(glam::DAffine3::from_translation(DVec3::Y * 0.25));
        let shaft = block([0.03, 0.55, 0.03], [0., 0.525, 0.]);
        let stick = jointed("stick", both(knob, &shaft), JointKind::Ball, DVec3::Y, [0., 0.25, 0.], [-lean, lean]);
        vec![part("base", both(foot, &post)), stick]
    };
    clean(arm(20.));
    let r = report(arm(80.));
    assert!(r.findings.iter().any(|f| f.code == "joint_collision" && f.parts.contains(&"stick".to_owned())), "{}", show(&r));
}

/// Links in a row, each hinged to the one before. Link `odd` carries a post
/// that the next one turns into.
fn links(count: usize, odd: usize) -> Vec<Part> {
    (0..count)
        .map(|i| {
            let x = i as f64 * 0.11;
            let mut solid = block([0.1, 0.05, 0.05], [x, 0.5, 0.]);
            if i == odd {
                solid = both(solid, &block([0.02, 0.05, 0.05], [x + 0.03, 0.56, 0.]));
            }
            let limits = if i == odd + 1 { [-5., 120.] } else { [-5., 5.] };
            let mut p = jointed(&format!("l{i}"), solid, JointKind::Hinge, DVec3::Z, [x - 0.055, 0.5, 0.], limits);
            if i == 0 {
                (p.joint, p.parent) = (None, None);
            } else {
                (p.parent, p.origin) = (Some(i - 1), DVec3::X * 0.11);
            }
            p
        })
        .collect()
}
#[test]
fn a_long_chain_is_checked_in_part_and_says_so() {
    let r = report(links(150, 140));
    // All the links float, and the list is cut short, but this is still said.
    let f = r.findings.iter().find(|f| f.code == motion::NOT_TESTED).unwrap_or_else(|| panic!("{}", show(&r)));
    assert!(f.level == Level::Note && f.message.contains("of 11175 pairs of parts with every two joints") && f.parts.len() == 2, "{f:?}");
    assert!(r.findings.len() <= MOST);
}
#[test]
fn a_budget_buys_the_likeliest_collisions_and_the_same_ones_each_time() {
    let mut m = model(links(40, 30));
    m.clips.push(Clip {
        name: "curl".into(),
        seconds: 1.,
        looping: false,
        tracks: vec![Track {
            target: Target::Part(20),
            keys: [0., 0.01]
                .map(|x| Key { time: x * 100., translation: DVec3::X * (0.11 + x), rotation: glam::DQuat::IDENTITY, scale: DVec3::ONE })
                .to_vec(),
        }],
    });
    let ask = |cache: Option<&Cache>, threads: usize, budget: u64| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| {
            let scene = Scene::with(&m, cache);
            let contacts = rest::contacts(&scene);
            motion::within(&scene, &contacts, budget)
        })
    };
    let cache = Cache::default();
    let small = ask(None, 1, 20_000);
    let hit = small.iter().find(|f| f.code == "joint_collision").unwrap_or_else(|| panic!("{small:?}"));
    assert!(hit.message.contains("`l31`") && hit.message.contains("`l30`"), "{hit:?}");
    let note = small.iter().find(|f| f.code == motion::NOT_TESTED).unwrap();
    assert!(["whole range", "two joints", "all joints", "clip `curl`"].iter().all(|w| note.message.contains(w)), "{note:?}");
    // Neither threads nor what an earlier check kept make a difference.
    for (cache, threads) in [(None, 7), (Some(&cache), 3), (Some(&cache), 2)] {
        assert_eq!(ask(cache, threads, 20_000), small);
    }
    // With enough there is nothing left to say, and the same is found.
    let all = ask(None, 4, u64::MAX / 2);
    assert!(all.contains(hit) && all.iter().all(|f| f.code != motion::NOT_TESTED), "{all:?}");
}

/// Run with `cargo test --release -- --ignored --nocapture speed`.
#[test]
#[ignore = "a timing, not a check"]
fn speed() {
    // 30 dense parts, 50,000 triangles, stacked and side by side.
    let build = |joints: bool| {
        let mut parts = vec![part("bed", block([4., 0.1, 4.], [0., 0.05, 0.]))];
        for i in 0..29 {
            let (x, z) = ((i % 6) as f64 * 0.6 - 1.5, (i / 6) as f64 * 0.6 - 1.2);
            let drum = pipe(0.25, 0.2, 0.4, 216, [x, 0.3, z]);
            let p = if joints && i % 3 == 0 {
                jointed(&format!("p{i}"), drum, JointKind::Hinge, DVec3::Y, [x + 0.2, 0., z], [-60., 60.])
            } else {
                under(part(&format!("p{i}"), drum), 0)
            };
            parts.push(p);
        }
        model(parts)
    };
    for joints in [false, true] {
        let m = build(joints);
        let t = std::time::Instant::now();
        let scene = scene::Scene::new(&m);
        let a = t.elapsed();
        let stats = parts::measure(&scene);
        let b = t.elapsed();
        let contacts = rest::contacts(&scene);
        let c = t.elapsed();
        let n = rest::findings(&scene, &contacts).len();
        let d = t.elapsed();
        let k = motion::findings(&scene, &contacts).len();
        let e = t.elapsed();
        whole::findings(&scene, &stats, &Default::default(), false);
        println!(
            "{} triangles: trees {a:?}, parts {:?}, contacts {:?}, rest {:?} ({n}), motion {:?} ({k}), whole {:?}, all {:?}",
            m.triangles(), b - a, c - b, d - c, e - d, t.elapsed() - e, t.elapsed()
        );
    }
}
