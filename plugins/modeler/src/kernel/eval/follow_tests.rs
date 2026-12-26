//! Joints that follow others: where a linkage puts them, clips, what the
//! checks see, and what a recipe cannot ask for.
use crate::kernel::{
    check::{self, Level},
    doc::Doc,
    eval,
    fault::Fault,
    model::{Model, Target},
    reach,
};
use std::collections::BTreeMap;

pub const LIFT: &str = include_str!("samples/lift.psy");
pub const PUMP: &str = include_str!("samples/pump.psy");

fn cooked(text: &str) -> Result<(Model, Doc), Box<Fault>> {
    let run = crate::kernel::recipe::program(text, &Default::default())?;
    let (model, _) = eval::evaluate(&run.doc, &mut Default::default())?;
    Ok((model, run.doc))
}
fn model(text: &str) -> Model {
    cooked(text).unwrap_or_else(|e| panic!("{e:?}")).0
}
fn pose(name: &str, x: f64) -> BTreeMap<String, f64> {
    [(name.to_owned(), x)].into()
}
/// What a joint does for a value of the one that leads.
fn led(m: &Model, part: &str, head: &str, x: f64) -> f64 {
    let (i, h) = (m.find(part).unwrap(), m.find(head).unwrap());
    crate::kernel::follow::values(&m.parts, |k| if k == h { x } else { 0. })[i]
}
/// A crank of `r` at the origin, a rod of `l` and a piston or a rocker.
fn crank(joint: &str, r: f64, pin: [f64; 2], follower: &str) -> String {
    format!(
        "const base = part(\"base\", box(0.1, 0.1, 0.1).at([0, 0, -1]))
         const crank = part(\"crank\", box({r}, 0.02, 0.02).at([{r} / 2, 0, 0]).mark(\"pin\", [{r}, 0, 0], \"front\"), {{ parent: base, joint: {joint} }})
         const out = part(\"out\", box(0.1, 0.1, 0.02).at([{x}, {y}, 0.1]).mark(\"pin\", [{x}, {y}, 0], \"front\"), {{ parent: base, joint: {follower} }})
         part(\"rod\", box(0.01, 0.1, 0.01).at([0, 0.05, 0]), {{ reach: {{ from: crank.at(\"pin\"), to: out.at(\"pin\") }} }})",
        x = pin[0],
        y = pin[1]
    )
}

#[test]
fn a_piston_goes_where_its_crank_and_rod_put_it() {
    // In line at rest, which is the outer dead centre: the crank turns all round.
    let text = crank("spin({ axis: \"z\", at: [0, 0, 0] })", 0.1, [0.5, 0.], "slider({ axis: \"x\", limits: [-0.3, 0.01], follows: { joint: \"crank\", keeps: \"rod\" } })");
    let m = model(&text);
    let mut worst = 0f64;
    for k in -200..400 {
        let a = f64::from(k) * 0.03;
        let want = 0.1 * a.cos() + (0.4f64.powi(2) - (0.1 * a.sin()).powi(2)).sqrt() - 0.5;
        worst = worst.max((led(&m, "out", "crank", a) - want).abs());
    }
    assert!(worst < 5e-5, "{worst}");
    let limits = m.parts[2].joint.as_ref().unwrap().limits.unwrap();
    assert!((limits[0] + 0.2).abs() < 1e-4 && limits[1].abs() < 1e-4, "{limits:?}");
}

#[test]
fn a_parallel_crank_goes_round_with_the_other_through_the_places_where_all_is_in_line() {
    let text = crank("spin({ axis: \"z\", at: [0, 0, 0] })", 0.1, [0.6, 0.], "spin({ axis: \"z\", at: [0.5, 0, 0], follows: { joint: \"crank\", keeps: \"rod\" } })");
    // Built in line, it cannot be told from one that turns the other way.
    let e = cooked(&text).unwrap_err();
    assert_eq!((e.code.as_str(), e.part.as_deref()), ("follow_either", Some("out")), "{e:?}");
    // A quarter turn on, it can.
    let turned = "const base = part(\"base\", box(0.1, 0.1, 0.1).at([0, 0, -1]))
        const crank = part(\"crank\", box(0.02, 0.1, 0.02).at([0, 0.05, 0]).mark(\"pin\", [0, 0.1, 0], \"front\"), { parent: base, joint: spin({ axis: \"z\", at: [0, 0, 0] }) })
        const out = part(\"out\", box(0.02, 0.1, 0.02).at([0.5, 0.05, 0]).mark(\"pin\", [0.5, 0.1, 0], \"front\"), { parent: base, joint: spin({ axis: \"z\", at: [0.5, 0, 0], follows: { joint: crank, keeps: \"rod\" } }) })
        part(\"rod\", box(0.01, 0.1, 0.01).at([0, 0.05, 0]), { reach: { from: crank.at(\"pin\"), to: out.at(\"pin\") } })";
    let m = model(turned);
    for k in -40..80 {
        let a = f64::from(k) * 0.2;
        assert!((led(&m, "out", "crank", a) - a).abs() < 1e-3, "{a} {}", led(&m, "out", "crank", a));
    }
    assert_eq!(m.parts[2].joint.as_ref().unwrap().limits, None);
}

#[test]
fn a_link_keeps_its_length_through_the_whole_range() {
    let m = model(PUMP);
    let (lever, link, board, fold) = (m.find("lever").unwrap(), m.find("link").unwrap(), m.find("board").unwrap(), m.find("fold_1").unwrap());
    let [lo, hi] = m.parts[lever].joint.as_ref().unwrap().limits.unwrap();
    let long = m.parts[link].reach.as_ref().unwrap().way.length();
    for k in 0..=200 {
        let x = lo + (hi - lo) * f64::from(k) / 200.;
        let at = m.world(&pose("lever", x));
        let far = reach::distance(&m.parts, link, &at);
        assert!((far - long).abs() < 5e-5, "{x}: {far} {long}");
        assert!((led(&m, "fold_1", "lever", x) - 0.7 * led(&m, "board", "lever", x)).abs() < 1e-12);
    }
    // Each has the way that the one before it leaves it.
    let limits = |i: usize| m.parts[i].joint.as_ref().unwrap().limits.unwrap();
    assert!((limits(fold)[0] - 0.7 * limits(board)[0]).abs() < 1e-9 && limits(board)[0] < -0.2 && limits(board)[1] == 0., "{:?}", limits(board));
}

#[test]
fn a_linkage_passes_the_check_and_one_that_hits_something_does_not() {
    for text in [PUMP, LIFT] {
        let (m, doc) = cooked(text).unwrap_or_else(|e| panic!("{e:?}"));
        let found = check::check(&m, &doc).findings;
        assert!(found.iter().all(|f| f.level != Level::Problem && f.code != "motion_not_tested"), "{found:#?}");
    }
    // A post under the deck is no trouble. One above it stops the way up, and the joint that
    // leads is the one to limit.
    let blocked = format!("{LIFT}\npart(\"roof\", box(0.3, 0.05, 0.3).at([0, 0.85, 0]).add(box(0.05, 0.86, 0.05).at([0, 0.43, 0.4]), box(0.05, 0.05, 0.4).at([0, 0.85, 0.22])))");
    let (m, doc) = cooked(&blocked).unwrap();
    let found = check::check(&m, &doc).findings;
    let hit = found.iter().find(|f| f.code == "joint_collision").unwrap_or_else(|| panic!("{found:#?}"));
    assert!(hit.parts.contains(&"arm".into()) && hit.parts.contains(&"roof".into()) && hit.pose.contains_key("arm") && hit.fix.contains("`arm`"), "{hit:?}");
}

#[test]
fn a_deck_on_a_scissor_lift_goes_straight_up() {
    let m = model(LIFT);
    let deck = m.find("deck").unwrap();
    let rest = m.world(&BTreeMap::new())[deck];
    for a in [5f64, 20., 45.] {
        let at = m.world(&pose("arm", a.to_radians()))[deck];
        let up = 1.2 * ((12. + a).to_radians().sin() - 12f64.to_radians().sin());
        assert!((at.translation - rest.translation - glam::DVec3::Y * up).length() < 1e-9 && at.matrix3.abs_diff_eq(rest.matrix3, 1e-12), "{a}");
    }
}

#[test]
fn a_clip_of_the_leader_moves_all_of_them() {
    let text = format!("{PUMP}\nclip(\"pump\", {{ seconds: 2, loop: true, tracks: {{ lever: [[0, 0, \"smooth\"], [1, -22, \"smooth\"], [2, 0]] }} }})");
    let m = model(&text);
    let c = &m.clips[0];
    let i = m.find("lever").unwrap();
    for name in ["board", "fold_0", "fold_1", "link"] {
        assert!(c.tracks.iter().any(|t| t.target == Target::Part(m.find(name).unwrap())), "{name}");
    }
    let mut worst = 0f64;
    for k in 0..=400 {
        let time = f64::from(k) / 200.;
        let at = reach::during(&m.parts, c, time);
        // The angle that the clip shows the lever at.
        let q = c.tracks.iter().find(|t| t.target == Target::Part(i)).unwrap().at(time).to_scale_rotation_translation().1;
        let want = m.world(&pose("lever", 2. * q.z.atan2(q.w)));
        for name in ["board", "fold_0", "link"] {
            let p = m.find(name).unwrap();
            worst = m.parts[p].solid.points.iter().map(|&x| at[p].transform_point3(x).distance(want[p].transform_point3(x))).fold(worst, f64::max);
        }
    }
    assert!(worst < 5e-4, "{worst}");
    let keys: usize = c.tracks.iter().map(|t| t.keys.len()).sum();
    assert!(keys < 1500, "{keys}");
}

/// Two leaves on one frame, with something said about the right one.
fn doors(right: &str, more: &str) -> String {
    format!(
        "const frame = part(\"frame\", box(2.2, 0.1, 0.1).at([0, 2.1, 0]))
         const left = part(\"left\", box(0.9, 2, 0.04).at([-0.5, 1, -0.1]), {{ parent: frame, joint: hinge({{ axis: \"y\", at: [-1, 1, -0.12], limits: [0, 100] }}) }})
         const right = part(\"right\", box(0.9, 2, 0.04).at([0.5, 1, -0.1]), {{ parent: frame, joint: {right} }})
         {more}"
    )
}
fn leaf(follows: &str) -> String {
    format!("hinge({{ axis: \"y\", at: [1, 1, -0.12], follows: {follows} }})")
}

#[test]
fn how_a_joint_follows_is_said_in_recipe_units() {
    let of = |right: &str| led(&model(&doors(right, "")), "right", "left", 1.);
    assert!((of(&leaf("left")) - 1.).abs() < 1e-12);
    assert!((of(&leaf("{ joint: \"left\", times: -1 }")) + 1.).abs() < 1e-12);
    assert!((of(&leaf("{ joint: left, values: [[0, 0], [100, -50]] }")) + 0.5).abs() < 1e-12);
    // Metres for each degree.
    let slider = "slider({ axis: \"x\", follows: { joint: left, times: 0.01 } })";
    assert!((of(slider) - 0.01f64 * 1f64.to_degrees()).abs() < 1e-12);
    // It can come before what it follows, and a gear train goes on.
    let train = "const base = part(\"base\", box(1, 0.1, 0.1))
        const wheel = (name, x, joint) => part(name, cylinder(0.1, 0.02, { axis: \"z\" }).at([x, 0.3, 0]), { parent: base, joint })
        wheel(\"c\", 0.5, spin({ axis: \"z\", follows: { joint: \"b\", times: -0.5 } }))
        wheel(\"b\", 0.25, spin({ axis: \"z\", follows: { joint: \"a\", times: -2 } }))
        wheel(\"a\", 0, spin({ axis: \"z\" }))";
    assert!((led(&model(train), "c", "a", 0.7) - 0.7).abs() < 1e-12);
}

#[test]
fn an_assembly_brings_its_linkage_along() {
    let m = model(
        "const pair = assembly(box(2, 0.1, 0.1), {
           left: { shape: box(0.9, 1, 0.04).at([-0.5, -0.6, 0]), joint: hinge({ axis: \"y\", at: [-1, 0, 0], limits: [0, 90] }) },
           right: { shape: box(0.9, 1, 0.04).at([0.5, -0.6, 0]), joint: hinge({ axis: \"y\", at: [1, 0, 0], follows: { joint: \"left\", times: -1 } }) } })
         part(\"gate\", pair.at([0, 2, 0]))
         part(\"other\", pair.at([0, 2, 5]))",
    );
    assert!((led(&m, "gate_right", "gate_left", 0.5) + 0.5).abs() < 1e-12);
    assert_eq!(led(&m, "other_right", "gate_left", 0.5), 0.);
}

#[test]
fn what_cannot_follow_says_why_and_what_to_write() {
    let gate = |f: &str| doors(&leaf(f), "");
    let cases: Vec<(String, &str, &str, &str)> = vec![
        (gate("\"lefd\""), "unknown_part", "lefd", "`left`"),
        (gate("\"frame\""), "follow_joint", "has none", "`left`"),
        (gate("\"right\""), "follow_cycle", "`right` to `right`", "Leave `follows` out"),
        (doors(&leaf("\"b\""), "part(\"b\", box(1, 1, 1).at([0, 0, 3]), { parent: frame, joint: hinge({ axis: \"y\", at: [0, 0, 3], follows: \"right\" }) })"), "follow_cycle", "circle", "Leave"),
        (gate("{ joint: left, times: 0 }"), "follow_way", "never moves", "times: -1"),
        (gate("{ joint: left, values: [[0, 0], [50, 50]] }"), "follow_values", "only cover 0° to 50°", "at 100"),
        (gate("{ joint: left, values: [[0, 10], [100, 50]] }"), "follow_values", "built with both joints at 0", "[0, 0]"),
        (gate("{ joint: left, values: [[0, 0], [0, 5], [100, 50]] }"), "follow_values", "two pairs", "once"),
        (gate("{ joint: left, keeps: \"frame\" }"), "follow_link", "does not reach", "reach: { from, to }"),
        (doors("slider({ axis: \"x\", follows: left })", ""), "follow_way", "slides", "times:"),
        (doors("hinge({ axis: \"y\", at: [1, 1, -0.12], limits: [-60, 0], follows: { joint: left, times: -1 } })", ""), "follow_limits", "-100° to 0°", "limits: [0, 60]"),
        (doors("spin({ axis: \"y\" })", "part(\"b\", box(1, 1, 1).at([0, 0, 3]), { parent: frame, joint: slider({ axis: \"x\", follows: { joint: right, times: 0.1 } }) })"), "follow_endless", "without end", "values:"),
        (doors("spin({ axis: \"y\" })", "part(\"b\", box(1, 1, 1).at([0, 0, 3]), { parent: frame, joint: slider({ axis: \"x\", follows: { joint: right, values: [[0, 0], [360, 1]] } }) })"), "follow_values", "jump", "End with [360, 0]"),
        (doors(&leaf("{ joint: left, times: 5 }"), ""), "follow_turns", "at most 360", "spin("),
    ];
    for (text, code, message, fix) in cases {
        let e = cooked(&text).err().unwrap_or_else(|| panic!("no fault in {text}"));
        assert!(e.code == code && e.message.contains(message) && e.fix.contains(fix), "{text}\n{e:?}");
        assert!(e.line.is_some(), "{e:?}");
    }
    let clip = doors(&leaf("{ joint: left, times: -1 }"), "clip(\"open\", { tracks: { right: [[0, 0], [1, -90]] } })");
    let e = cooked(&clip).unwrap_err();
    assert!(e.code == "clip_follows" && e.fix.contains("move `left`"), "{e:?}");
}

#[test]
fn a_link_that_is_too_short_names_the_value_where_it_ends() {
    // The rocker is 0.1 long and the crank 0.3, so the crank cannot go round.
    let text = crank("hinge({ axis: \"z\", at: [0, 0, 0], limits: [0, 170] })", 0.3, [0.6, 0.1], "hinge({ axis: \"z\", at: [0.6, 0, 0], follows: { joint: \"crank\", keeps: \"rod\" } })");
    let e = cooked(&text).unwrap_err();
    assert_eq!((e.code.as_str(), e.part.as_deref()), ("follow_reach", Some("out")), "{e:?}");
    // With the limits that it names, it works.
    let limits = e.fix.split("limits: ").nth(1).unwrap().split_inclusive(']').next().unwrap();
    let m = model(&text.replace("[0, 170]", limits));
    assert!(m.parts[2].joint.as_ref().unwrap().limits.unwrap()[1] > 0.3);
}
