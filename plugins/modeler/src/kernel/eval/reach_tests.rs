//! Parts that reach between two others: where their ends lie in every pose,
//! what stretches and how, clips, and what the checks say about them.
use crate::kernel::{
    check::{self, Finding},
    eval,
    fault::Fault,
    model::Model,
    reach,
};
use glam::DVec3;
use std::collections::BTreeMap;

pub const DIGGER: &str = include_str!("samples/digger.psy");
pub const MAST: &str = include_str!("samples/mast.psy");

fn cooked(text: &str) -> Result<(Model, crate::kernel::doc::Doc), Box<Fault>> {
    let run = crate::kernel::recipe::program(text, &Default::default())?;
    let (model, _) = eval::evaluate(&run.doc, &mut Default::default())?;
    Ok((model, run.doc))
}
fn model(text: &str) -> Model {
    cooked(text).unwrap_or_else(|e| panic!("{e:?}")).0
}
fn fault(text: &str) -> Box<Fault> {
    cooked(text).err().unwrap_or_else(|| panic!("no fault in {text}"))
}
fn findings(text: &str) -> Vec<Finding> {
    let (model, doc) = cooked(text).unwrap_or_else(|e| panic!("{e:?}"));
    check::check(&model, &doc).findings
}
/// Ten poses, with every joint going through its range at its own pace.
fn poses(m: &Model) -> Vec<BTreeMap<String, f64>> {
    let joints: Vec<_> = m.parts.iter().filter_map(|p| Some((p.name.clone(), p.joint.as_ref()?.limits?))).collect();
    (0..10)
        .map(|k| joints.iter().enumerate().map(|(n, (name, [lo, hi]))| (name.clone(), lo + (hi - lo) * f64::from((k * (2 * n as u32 + 1)) % 10) / 9.)).collect())
        .collect()
}
/// Two posts, the second of which slides away from the first.
fn posts(extra: &str) -> String {
    format!(
        "const a = part(\"a\", box(0.1, 0.1, 0.1).at([0, 0.05, 0]))
         const b = part(\"b\", box(0.1, 0.1, 0.1).at([0.6, 0.05, 0]), {{ parent: a, joint: slider({{ axis: \"x\", limits: [0, 1] }}) }})
         {extra}"
    )
}

#[test]
fn the_ends_lie_on_their_places_in_every_pose() {
    for text in [DIGGER, MAST] {
        let m = model(text);
        let mut seen = 0;
        for pose in poses(&m) {
            let at = m.world(&pose);
            for (i, p) in m.parts.iter().enumerate() {
                let Some(r) = &p.reach else { continue };
                let up = p.parent.unwrap();
                let (near, far) = (at[up].transform_point3(r.from), at[r.to].transform_point3(r.at));
                let own = |y: f64| at[i].transform_point3(r.way.normalize() * y);
                let Some(run) = r.run else {
                    // It begins at one place and points at the other.
                    assert!(own(0.).distance(near) < 1e-9, "{}", p.name);
                    assert!((own(1.) - own(0.)).angle_between(far - near) < 1e-7, "{}", p.name);
                    seen += 1;
                    continue;
                };
                if run.piece > 0 {
                    continue;
                }
                seen += 1;
                // All pieces together, from the first to the last.
                let starts: Vec<f64> = (0..m.parts.len())
                    .filter(|&k| m.parts[k].reach.as_ref().and_then(|r| r.run).is_some_and(|r| r.first == i))
                    .map(|k| (at[k].translation - near).dot((far - near).normalize()))
                    .collect();
                assert!(starts.iter().any(|x| x.abs() < 1e-9));
                let mut order = starts.clone();
                order.sort_by(f64::total_cmp);
                assert!(order.windows(2).all(|w| w[1] - w[0] <= run.length + 1e-9), "a gap in {}: {order:?}", p.name);
                let past = order[order.len() - 1] + run.length - near.distance(far);
                let most = if run.pitch > 0. { run.pitch } else { 1e-4 };
                assert!((-1e-4..most).contains(&past), "{} ends {past} past its place", p.name);
                // Links lie on links.
                if run.pitch > 0. {
                    assert!(starts.iter().all(|x| (x / run.pitch - (x / run.pitch).round()).abs() < 1e-6), "{starts:?}");
                }
            }
        }
        assert!(seen >= 40, "{seen}");
    }
}

#[test]
fn a_link_keeps_its_size_however_long_the_chain_gets() {
    let m = model(MAST);
    let first = m.find("rear_right").unwrap();
    let all: Vec<usize> = (0..m.parts.len()).filter(|&k| m.parts[k].reach.as_ref().and_then(|r| r.run).is_some_and(|r| r.first == first)).collect();
    assert!(all.len() >= 3, "{}", all.len());
    for pose in poses(&m) {
        let at = m.world(&pose);
        for &k in &all {
            assert!(std::sync::Arc::ptr_eq(&m.parts[k].solid, &m.parts[first].solid));
            for axis in DVec3::AXES {
                assert!((at[k].transform_vector3(axis).length() - 1.).abs() < 1e-9);
            }
        }
    }
}

#[test]
fn a_model_stands_as_it_was_drawn() {
    // At rest nothing turns or shifts, to the last bit.
    let m = model(DIGGER);
    for (p, at) in m.parts.iter().zip(m.world(&BTreeMap::new())) {
        assert_eq!(at.matrix3, glam::DMat3::IDENTITY, "{}", p.name);
    }
    // The front of an upright shape stays in front, whichever way it goes.
    for way in [DVec3::new(0., 1., -1.), DVec3::new(0., -1., -0.3), DVec3::NEG_Y, DVec3::Y] {
        let turn = reach::stand(way).unwrap();
        assert!((turn * DVec3::Y).distance(way.normalize()) < 1e-12);
        assert!((turn * DVec3::NEG_Z).z < 0. || way.z.abs() > way.y.abs(), "{way}");
    }
    assert!(reach::stand(DVec3::ZERO).is_none());
}

#[test]
fn the_same_recipe_gives_the_same_bytes() {
    for text in [DIGGER, MAST] {
        let bytes = || crate::kernel::glb::write(&model(text)).unwrap();
        assert_eq!(bytes(), bytes());
    }
}

#[test]
fn a_clip_carries_them_along() {
    for text in [DIGGER, MAST] {
        let m = model(text);
        let c = &m.clips[0];
        let paths = reach::paths(&m.parts);
        let (mut worst, mut seen) = (0f64, 0);
        for k in 0..=997 {
            let time = c.seconds * f64::from(k) / 997.;
            // What the file has, against what the ends say.
            let at = reach::during(&m.parts, c, time);
            for (i, p) in m.parts.iter().enumerate() {
                if p.reach.is_none() || paths[i].concat().is_empty() {
                    continue;
                }
                let Some(t) = c.tracks.iter().find(|t| t.target == crate::kernel::model::Target::Part(i)) else { continue };
                let shown = at[p.parent.unwrap()] * t.at(time);
                let tip = p.reach.as_ref().unwrap().way.normalize() * reach::extent(p)[1];
                // The jump of a piece to its next link takes a tenth of a millisecond.
                let jumps = t.keys.windows(2).any(|w| w[0].time <= time && time <= w[1].time && w[1].time - w[0].time < 3e-4);
                if !jumps {
                    worst = worst.max(shown.transform_point3(tip).distance(at[i].transform_point3(tip)));
                    seen += 1;
                }
            }
        }
        assert!(seen > 3000 && worst < 1e-4, "{seen} {worst}");
    }
}

#[test]
fn trial_models_have_no_faults_in_what_reaches() {
    for text in [DIGGER, MAST] {
        let all = findings(text);
        let about: Vec<_> = all.iter().filter(|f| f.level != check::Level::Note).map(|f| format!("{} {}", f.code, f.message)).collect();
        println!("{about:#?}");
        assert!(!all.iter().any(|f| f.code.starts_with("reach_")), "{about:#?}");
    }
}

#[test]
fn halves_that_come_apart_are_reported_with_the_pose() {
    let ram = |long: f64| {
        posts(&format!(
            "part(\"barrel\", cylinder(0.03, {long}).at([0, {long} / 2, 0]), {{ reach: {{ from: a.at(\"top\"), to: b.at(\"top\") }} }})
             part(\"rod\", cylinder(0.02, {long}).at([0, {long} / 2, 0]), {{ reach: {{ from: b.at(\"top\"), to: a.at(\"top\") }} }})"
        ))
    };
    let of = |text: &str| findings(text).into_iter().filter(|f| f.code.starts_with("reach_")).collect::<Vec<_>>();
    // Two halves of 0.55 m over 1.6 m leave half a metre open.
    let apart = of(&ram(0.55));
    assert_eq!(apart.len(), 1, "{apart:?}");
    assert_eq!(apart[0].code, "reach_apart");
    assert!(apart[0].message.contains("500 mm") && apart[0].message.contains("`b` at 1 m"), "{}", apart[0].message);
    assert_eq!(apart[0].pose["b"], 1.);
    // Longer than the shortest way: they come out behind.
    let long = of(&ram(0.9));
    assert_eq!(long.iter().map(|f| f.code.as_str()).collect::<Vec<_>>(), ["reach_too_long"], "{long:?}");
    assert!(of(&posts(
        "part(\"barrel\", cylinder(0.03, 0.59).at([0, 0.295, 0]), { reach: { from: a.at(\"top\"), to: b.at(\"top\") } })
         part(\"sleeve\", cylinder(0.025, 0.59).at([0, 0.295, 0]), { reach: { from: a.at(\"top\"), to: b.at(\"top\"), stretch: true } })"
    )).is_empty());
}

#[test]
fn what_cannot_reach_is_refused_with_a_way_out() {
    let rod = "cylinder(0.02, 0.4).at([0, 0.2, 0])";
    let on = |reach: &str| fault(&posts(&format!("part(\"rod\", {rod}, {{ reach: {reach} }})")));
    // Both on one part, which the recipe itself can tell.
    let e = on("{ from: a.at(\"top\"), to: a.at(\"left\") }");
    assert!(e.message.contains("nothing to follow"), "{e:?}");
    // Both on parts that never move against each other.
    let e = fault(&posts(&format!("const c = part(\"c\", box(0.1, 0.1, 0.1).at([0, 0.15, 0.3]), {{ parent: a }})\n part(\"rod\", {rod}, {{ reach: {{ from: a.at(\"top\"), to: c.at(\"top\") }} }})")));
    assert_eq!(e.code, "reach_still");
    // Both at one point.
    let e = fault(&posts(&format!("const c = part(\"c\", box(0.1, 0.1, 0.1).at([0, 0.15, 0]), {{ parent: a, joint: hinge({{ axis: \"y\", at: [0, 0.1, 0] }}) }})\n part(\"rod\", {rod}, {{ reach: {{ from: a.at(\"top\"), to: c.at(\"bottom\") }} }})")));
    assert_eq!(e.code, "reach_nowhere", "{e:?}");
    // No end to how long it must be.
    let e = fault(&format!("const a = part(\"a\", box(0.1, 0.1, 0.1)), b = part(\"b\", box(0.1, 0.1, 0.1).at([1, 0, 0]), {{ parent: a, joint: slider({{ axis: \"x\" }}) }})\npart(\"rod\", {rod}, {{ reach: {{ from: a.at(\"top\"), to: b.at(\"top\"), stretch: true }} }})"));
    assert_eq!(e.code, "reach_endless");
    // Far too short.
    let e = fault(&posts("part(\"rod\", cylinder(0.002, 0.02).at([0, 0.01, 0]), { reach: { from: a.at(\"top\"), to: b.at(\"top\"), stretch: true } })"));
    assert_eq!(e.code, "reach_pieces");
    assert!(e.fix.contains("0.06"), "{}", e.fix);
    // Physics has no body there.
    let e = fault(&posts(&format!("const r = part(\"rod\", {rod}, {{ reach: {{ from: a.at(\"top\"), to: b.at(\"top\") }} }})\npart(\"flag\", box(0.1, 0.1, 0.01).at([0.3, 0.3, 0]), {{ parent: r, joint: hinge({{ axis: \"y\", at: [0.3, 0.3, 0] }}) }})")));
    assert_eq!(e.code, "joint_on_reach");
    // A clip moves the ends, never the part itself.
    let e = fault(&posts(&format!("part(\"rod\", {rod}, {{ reach: {{ from: a.at(\"top\"), to: b.at(\"top\") }} }})\nclip(\"go\", {{ seconds: 1, tracks: {{ rod: [{{ time: 0, move: [0, 0, 0] }}, {{ time: 1, move: [0, 1, 0] }}] }} }})")));
    assert_eq!(e.code, "clip_reach");
    // With a joint of its own it would not know whom to follow.
    let e = fault(&posts(&format!("part(\"rod\", {rod}, {{ parent: a, reach: {{ from: a.at(\"top\"), to: b.at(\"top\") }} }})")));
    assert!(e.message.contains("parent and reach"), "{e:?}");
}

#[test]
fn parts_that_reach_for_each_other_in_a_circle_are_refused() {
    let run = crate::kernel::recipe::program(
        &posts(
            "const p = part(\"p\", cylinder(0.02, 0.4).at([0, 0.2, 0]), { reach: { from: a.at(\"top\"), to: b.at(\"top\") } })
             part(\"q\", cylinder(0.02, 0.4).at([0, 0.2, 0]), { reach: { from: b.at(\"top\"), to: p.at(\"top\") } })",
        ),
        &Default::default(),
    )
    .unwrap();
    // A recipe names only what it has made, so a circle takes an edited document.
    let mut doc = run.doc;
    assert!(eval::evaluate(&doc, &mut Default::default()).is_ok());
    let p = doc.parts.iter().position(|p| p.name == "p").unwrap();
    doc.parts[p].reach.as_mut().unwrap().on = "q".into();
    let e = eval::evaluate(&doc, &mut Default::default()).unwrap_err();
    assert_eq!(e.code, "reach_cycle", "{e:?}");
    assert!(e.message.contains("`p`") && e.message.contains("`q`"));
}

#[test]
fn moving_parts_run_into_a_ram_and_the_check_says_so() {
    // A post that the rod sweeps through as it leans over.
    let text = "const a = part(\"a\", box(1, 0.05, 0.6).at([0, 0.025, 0]))
        const b = part(\"b\", box(0.04, 0.6, 0.04).at([0.4, 0.35, 0]), { parent: a, joint: hinge({ axis: \"z\", at: [0.4, 0.05, 0], limits: [0, 60] }) })
        part(\"stake\", box(0.03, 0.3, 0.03).at([0.02, 0.2, 0]), { parent: a })
        part(\"rod\", cylinder(0.01, 0.55).at([0, 0.275, 0]), { reach: { from: a.at(\"left\"), to: b.at(\"top\") } })";
    let hit = findings(text).into_iter().find(|f| f.code == "joint_collision" && f.parts.iter().any(|p| p == "rod") && f.parts.iter().any(|p| p == "stake"));
    assert!(hit.is_some(), "{:#?}", findings(text).iter().map(|f| (&f.code, &f.message)).collect::<Vec<_>>());
}
