//! Clips: how keys turn and move parts, and goals for the ends of limbs.
use super::{
    tests::{edit, fault, model, near, read, stand},
    *,
};
use crate::kernel::model::{Key, Target};
use glam::{DAffine3, DQuat, DVec3};
use serde_json::{Value, json};

fn clip(looping: bool, seconds: f64, part: &str, keys: Value) -> Value {
    let mut v = stand();
    v["parts"][2]["joint"] = json!({"kind":"slider","axis":[0.,1.,0.],"pivot":{"at":"bottom"}});
    v["clips"] = json!([{"name":"go","seconds":seconds,"looping":looping,"tracks":[{"part":part,"keys":keys}]}]);
    v
}
fn keys(v: Value) -> Vec<Key> {
    model(v).clips.remove(0).tracks.remove(0).keys
}
/// What a player shows: straight lines and the shortest turn between samples.
fn play(keys: &[Key], time: f64) -> DAffine3 {
    let i = keys.partition_point(|k| k.time <= time).clamp(1, keys.len() - 1);
    let (a, b) = (keys[i - 1], keys[i]);
    let x = (time - a.time) / (b.time - a.time);
    let far = if a.rotation.dot(b.rotation) < 0. { -b.rotation } else { b.rotation };
    DAffine3::from_scale_rotation_translation(a.scale.lerp(b.scale, x), a.rotation.slerp(far, x), a.translation.lerp(b.translation, x))
}
fn about_x(m: DAffine3) -> f64 {
    let v = m.transform_vector3(DVec3::Y);
    v.z.atan2(v.y).to_degrees().rem_euclid(360.)
}

#[test]
fn a_hinge_turns_270_degrees_the_right_way() {
    for (ease, middle, early) in [("linear", 135., 67.5), ("smooth", 135., 42.1875)] {
        let k = keys(clip(false, 2., "lid", json!([{"time":0.,"value":0.,"ease":ease},{"time":2.,"value":270.}])));
        assert!((about_x(play(&k, 1.)) - middle).abs() < 0.3, "{}", about_x(play(&k, 1.)));
        assert!((about_x(play(&k, 0.5)) - early).abs() < 0.3, "{}", about_x(play(&k, 0.5)));
        assert!((about_x(play(&k, 2.)) - 270.).abs() < 1e-9);
        // Every sample stays at the pivot.
        k.iter().for_each(|k| near(k.translation, [0., 1.15 - 0.1, 0.3]));
    }
    let back = keys(clip(false, 1., "lid", json!([{"time":0.,"value":0.},{"time":1.,"value":-270.}])));
    assert!((about_x(play(&back, 0.5)) - 225.).abs() < 1e-6);
}

#[test]
fn step_holds_then_jumps() {
    let k = keys(clip(false, 2., "lid", json!([{"time":0.,"value":0.,"ease":"step"},{"time":1.,"value":90.}])));
    assert!(about_x(play(&k, 0.999)).abs() < 1e-9);
    assert!((about_x(play(&k, 1.)) - 90.).abs() < 1e-9 && (about_x(play(&k, 1.9)) - 90.).abs() < 1e-9);
    assert!(k.windows(2).all(|w| (w[0].time as f32) < w[1].time as f32));
}

#[test]
fn loops_close() {
    // Whole turns close by themselves.
    let k = keys(clip(true, 1., "lid", json!([{"time":0.,"value":0.},{"time":1.,"value":720.}])));
    let (a, b) = (k[0], *k.last().unwrap());
    assert!(a.rotation.dot(b.rotation).abs() > 1. - 1e-12 && b.time == 1.);
    assert!((about_x(play(&k, 0.125)) - 90.).abs() < 1e-6);
    // Keys that stop early lead back to the start.
    let k = keys(clip(true, 2., "lid", json!([{"time":0.,"value":10.},{"time":1.,"value":80.}])));
    assert!((about_x(play(&k, 1.5)) - 45.).abs() < 1e-6 && (about_x(play(&k, 2.)) - 10.).abs() < 1e-9);
    let e = fault(clip(true, 1., "lid", json!([{"time":0.,"value":0.},{"time":1.,"value":80.}])));
    assert_eq!((e.code.as_str(), e.part.as_deref(), e.line), ("clip_open_loop", Some("lid"), Some(5)));
}

#[test]
fn free_keys_combine_with_the_rest_pose_and_the_joint() {
    let k = keys(clip(false, 1., "post", json!([
        {"time":0.,"value":0.,"moveBy":[0.,0.,0.]},
        {"time":0.5,"rotate":[0.,0.,90.]},
        {"time":1.,"value":0.5,"moveBy":[1.,0.,0.],"rotate":[0.,0.,90.],"scale":[1.,2.,1.]}])));
    // The slider runs along the part's own axis, which now points to -X.
    let end = *k.last().unwrap();
    near(end.translation, [1. - 0.5, 0.1, 0.]);
    near(end.rotation * DVec3::Y, [-1., 0., 0.]);
    assert_eq!(end.scale, DVec3::new(1., 2., 1.));
    // Keys that leave something out do not touch it.
    near(play(&k, 0.5).translation, [0.5 - 0.25, 0.1, 0.]);
    let still = keys(clip(false, 1., "base", json!([{"time":0.5,"moveBy":[0.,1.,0.]}])));
    assert_eq!((still[0].rotation, still[0].translation), (DQuat::IDENTITY, DVec3::Y));
}

#[test]
fn a_clip_that_needs_too_many_samples_is_refused_before_they_are_made() {
    let spin = |count: usize| {
        let keys: Vec<Value> = (0..count).map(|i| json!({"time": i as f64 * 0.4, "rotate": [0., if i % 2 == 0 { 9e5 } else { -9e5 }, 0.]})).collect();
        clip(false, 3600., "lid", json!(keys))
    };
    // All of them would be 160 million, which took many seconds and gigabytes.
    let start = std::time::Instant::now();
    let e = fault(spin(8000));
    assert!(e.code == "clip_keys" && e.message.contains("20000"), "{e:?}");
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    // Right up to the limit it still builds. Each step turns 60 degrees.
    let turn = |steps: f64| clip(false, 3600., "lid", json!([{"time":0.,"value":0.},{"time":3600.,"value":steps * 60.}]));
    assert_eq!(keys(turn(15_000.)).len(), 15_001);
    let two = |more: f64| json!([{"time":0.,"value":0.},{"time":1800.,"value":600_000.},{"time":3600.,"value":600_000. - 60. * more}]);
    assert_eq!(keys(clip(false, 3600., "lid", two(9_999.))).len(), 20_000);
    assert_eq!(fault(clip(false, 3600., "lid", two(10_000.))).code, "clip_keys");
}
#[test]
fn clip_mistakes_are_explained() {
    let check = |v: Value, code: &str, fix: &str| {
        let e = fault(v);
        assert_eq!(e.code, code, "{e}");
        assert!(e.fix.contains(fix), "{e}");
    };
    let two = |a: Value, b: Value| json!([a, b]);
    check(clip(false, 1., "ldi", json!([{"time":0.,"value":0.}])), "unknown_part", "`lid`");
    check(clip(false, 1., "base", json!([{"time":0.,"value":0.}])), "clip_no_joint", "hinge");
    check(clip(false, 1., "lid", json!([{"time":3.,"value":0.}])), "clip_time", "seconds: 3");
    check(clip(false, 1., "lid", json!([{"time":0.}])), "clip_key", "value");
    check(clip(false, 1., "lid", json!([{"time":0.,"value":1.,"ease":"smoth"}])), "clip_ease", "`smooth`");
    check(clip(false, 1., "lid", two(json!({"time":0.5,"value":1.}), json!({"time":0.5,"value":2.}))), "clip_time", "step");
    check(clip(false, 0., "lid", json!([{"time":0.,"value":0.}])), "clip_length", "seconds");
    check(clip(false, 1., "lid", two(json!({"time":0.,"value":0.}), json!({"time":1.,"value":9e5 * 8.}))), "clip_key", "ordinary");
}

#[test]
fn bones_are_checked_and_can_be_animated() {
    let mut v = clip(false, 1., "tip", json!([{"time":0.,"rotate":[0.,0.,0.]},{"time":1.,"rotate":[90.,0.,0.]}]));
    v["rig"] = json!({"bones":[{"name":"root","head":[0.,0.,0.],"tail":[0.,1.,0.]},
        {"name":"tip","parent":"root","head":[0.,1.,0.],"tail":[0.,2.,0.]}],"skin":["base"]});
    let m = model(v.clone());
    assert_eq!(m.skeleton.as_ref().unwrap().bones[1].parent, Some(0));
    assert_eq!(m.clips[0].tracks[0].target, Target::Bone(1));
    near(m.clips[0].tracks[0].keys[0].translation, [0., 1., 0.]);
    v["rig"]["bones"][1]["parent"] = json!("rot");
    assert_eq!(fault(v).code, "unknown_bone");
}

#[test]
fn a_bone_that_hangs_from_another_one_binds_anew() {
    let rig = |parent: &str, skin: Value, rigid: Value| {
        let mut v = clip(false, 1., "lid", json!([{"time":0.,"value":0.},{"time":1.,"value":0.}]));
        v["rig"] = json!({"bones":[{"name":"low","head":[0.,0.,0.],"tail":[0.,0.05,0.]},
            {"name":"high","parent":"low","head":[0.,0.05,0.],"tail":[0.,0.1,0.]},
            {"name":"side","parent":parent,"head":[0.05,0.05,0.],"tail":[0.3,0.05,0.]}],"skin":skin,"rigid":rigid});
        read(v)
    };
    for (skin, rigid) in [(json!(["base"]), json!({})), (json!([]), json!({"base":"side"}))] {
        let mut cache = Cache::default();
        let mut made = |parent: &str| evaluate(&rig(parent, skin.clone(), rigid.clone()), &mut cache).unwrap().0;
        let (a, b) = (made("low"), made("high"));
        let fresh = model(serde_json::to_value(rig("high", skin.clone(), rigid.clone())).unwrap());
        assert_eq!(b.skeleton.as_ref().unwrap().weights, fresh.skeleton.as_ref().unwrap().weights);
        assert_eq!(b.parts[0].digest, fresh.parts[0].digest);
        assert_ne!(a.parts[0].digest, b.parts[0].digest);
        if rigid == json!({}) {
            assert_ne!(a.skeleton.unwrap().weights, b.skeleton.unwrap().weights, "the bones share the skin differently");
        }
    }
}

/// A pair of hips with one leg, and a clip of the tracks given.
fn walker(looping: bool, tracks: Value) -> Value {
    let mut v = clip(looping, 1., "lid", json!([]));
    v["clips"][0]["tracks"] = tracks;
    v["rig"] = json!({"bones":[{"name":"hips","head":[0.,1.,0.],"tail":[0.,1.2,0.]},
        {"name":"thigh","parent":"hips","head":[0.1,0.9,0.],"tail":[0.1,0.5,-0.02]},
        {"name":"shin","parent":"thigh","head":[0.1,0.5,-0.02],"tail":[0.1,0.1,0.]}],"skin":["base"]});
    v
}
/// Where the ankle is at a time.
fn ankle(m: &Model, time: f64) -> DVec3 {
    let posed = crate::kernel::organic::skin::moment(m, "go", time).unwrap();
    posed.skeleton.unwrap().bones[2].tail
}
#[test]
fn a_foot_stays_where_it_is_put_while_the_hips_move() {
    let foot = [0.12, 0.1, -0.05];
    let hips = json!({"part":"hips","keys":[{"time":0.,"moveBy":[0.,-0.06,0.],"rotate":[0.,0.,0.],"ease":"smooth"},{"time":0.4,"moveBy":[0.05,-0.25,0.1],"rotate":[0.,25.,0.],"ease":"smooth"},{"time":0.9,"moveBy":[0.,-0.06,0.],"rotate":[0.,0.,0.]}]});
    for looping in [false, true] {
        let m = model(walker(looping, json!([hips, {"part":"shin","keys":[{"time":0.2,"reach":foot}]}])));
        for i in 0..=50 {
            let at = ankle(&m, f64::from(i) / 50.);
            assert!(at.distance(foot.into()) < 1e-3, "{looping} {i}: {at}");
        }
        // The thigh has no track of its own, and gets one.
        assert_eq!(m.clips[0].tracks.iter().map(|t| t.target).collect::<Vec<_>>(), [Target::Bone(0), Target::Bone(2), Target::Bone(1)]);
    }
    // A still body needs no more than the keys.
    let m = model(walker(false, json!([{"part":"shin","keys":[{"time":0.,"reach":[0.1,0.2,-0.1]},{"time":1.,"reach":[0.1,0.2,-0.1]}]}])));
    assert!(m.clips[0].tracks.iter().all(|t| t.keys.len() == 2));
}
#[test]
fn a_reach_moves_in_a_straight_line_and_blends_with_turns() {
    let keys = json!([{"time":0.,"rotate":[0.,0.,0.],"ease":"smooth"},{"time":0.4,"reach":[0.1,0.3,-0.3]},{"time":0.8,"reach":[0.3,0.3,-0.1]},{"time":1.,"rotate":[0.,0.,0.]}]);
    let m = model(walker(false, json!([{"part":"shin","keys":keys}])));
    near(ankle(&m, 0.), [0.1, 0.1, 0.]);
    near(ankle(&m, 1.), [0.1, 0.1, 0.]);
    assert!(ankle(&m, 0.6).distance(DVec3::new(0.2, 0.3, -0.2)) < 1e-3, "{}", ankle(&m, 0.6));
    // The parent may have its own keys where the child does not reach.
    let thigh = |keys: Value| walker(false, json!([{"part":"thigh","keys":keys},{"part":"shin","keys":keys_of_reach()}]));
    let m = model(thigh(json!([{"time":0.,"rotate":[30.,0.,0.]},{"time":1.,"rotate":[30.,0.,0.]}])));
    assert!(ankle(&m, 0.).z < -0.1 && ankle(&m, 0.5).distance(DVec3::new(0.1, 0.3, -0.3)) < 1e-9);
    let e = fault(thigh(json!([{"time":0.5,"rotate":[30.,0.,0.]}])));
    assert_eq!((e.code.as_str(), e.part.as_deref()), ("bone_goal", Some("shin")), "{e}");
}
fn keys_of_reach() -> Value {
    json!([{"time":0.,"rotate":[0.,0.,0.]},{"time":0.5,"reach":[0.1,0.3,-0.3]},{"time":1.,"rotate":[0.,0.,0.]}])
}
#[test]
fn goals_are_for_bones_and_a_loop_must_close() {
    let e = fault(walker(false, json!([{"part":"lid","keys":[{"time":0.,"aim":[0.,1.,-1.]}]}])));
    assert_eq!((e.code.as_str(), e.part.as_deref()), ("bone_goal", Some("lid")));
    let e = fault(walker(true, json!([{"part":"hips","keys":[{"time":0.,"look":[0.,1.,-1.]},{"time":1.,"look":[1.,1.,0.]}]}])));
    assert_eq!(e.code, "clip_open_loop");
}
#[test]
fn a_moment_of_a_clip_is_a_model_with_its_parts_moved() {
    let m = model(clip(false, 2., "post", json!([{"time":0.,"rotate":[0.,0.,0.],"moveBy":[0.,0.,0.]},{"time":2.,"rotate":[0.,0.,90.],"moveBy":[0.,1.,0.]}])));
    let posed = crate::kernel::organic::skin::moment(&m, "go", 2.).unwrap();
    // The lid sits on the post and goes along, now to its left.
    let world = posed.world(&BTreeMap::new());
    let place = |i: usize| world[i].transform_point3(posed.parts[i].solid.bounds().unwrap().center());
    assert!(place(2).x < place(1).x - 0.4 && (place(2).y - place(1).y).abs() < 0.01, "{} {}", place(1), place(2));
    assert_eq!(posed.parts[0].solid, m.parts[0].solid);
    let start = crate::kernel::organic::skin::moment(&m, "go", 0.).unwrap();
    assert_eq!(start.bounds(), m.bounds());
    let e = crate::kernel::organic::skin::moment(&m, "goo", 0.).unwrap_err();
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("unknown_clip", "\"go\""));
    assert_eq!(crate::kernel::organic::skin::moment(&m, "go", 3.).unwrap_err().code, "clip_time");
}
#[test]
fn a_screw_climbs_by_its_pitch_as_it_turns() {
    let v = edit(clip(false, 2., "lid", json!([{"time":0.,"value":0.},{"time":2.,"value":720.}])), "/parts/0/joint",
        json!({"kind":"screw","axis":[1.,0.,0.],"pivot":{"of":4,"at":"back"},"limits":[0.,720.],"pitch":0.1}));
    let k = keys(v.clone());
    let (start, half, end) = (play(&k, 0.).translation, play(&k, 0.5), play(&k, 2.).translation);
    near(end - start, [0.2, 0., 0.]);
    near(half.translation - start, [0.05, 0., 0.]);
    assert!((about_x(half) - 180.).abs() < 1e-6);
    // A pose agrees with the clip.
    let m = model(v.clone());
    near(m.parts[2].joint.as_ref().unwrap().motion(720f64.to_radians()).translation, [0.2, 0., 0.]);
    // Two turns on it looks the same but is somewhere else, so a loop jumps.
    assert_eq!(fault(edit(v.clone(), "/clips/0/looping", json!(true))).code, "clip_open_loop");
    assert_eq!(fault(edit(v.clone(), "/parts/0/joint/pitch", json!(0))).code, "joint_pitch");
    assert_eq!(fault(edit(v, "/parts/0/joint/kind", json!("spin"))).code, "joint_pitch");
}
#[test]
fn a_part_and_a_bone_need_different_names() {
    let text = |bone: &str| format!("part(\"jaw\", box(0.1, 1, 0.1))\nrig([{{ name: \"{bone}\", head: [0, -0.5, 0], tail: [0, 0.5, 0] }}])");
    let build = |bone: &str| evaluate(&crate::kernel::recipe::run(&text(bone), &Default::default()).unwrap(), &mut Default::default());
    assert!(build("chin").is_ok());
    let fault = build("jaw").unwrap_err();
    assert_eq!(fault.code, "bone_name");
    assert!(fault.fix.contains("jaw_skin"), "{fault}");
}
#[test]
fn a_bone_without_a_radius_carries_its_part_and_leaves_the_skin_alone() {
    let built = |radius: &str| {
        let text = format!("part(\"body\", blend([sphere(0.2), sphere(0.15).at([0, 0.2, 0])], 0.05))\npart(\"arm\", box(0.02, 0.3, 0.06).at([0.2, 0, 0]), {{ bone: \"wing\" }})\n\
            rig([{{ name: \"hips\", head: [0, -0.15, 0], tail: [0, 0.1, 0] }}, {{ name: \"wing\", parent: \"hips\", head: [0.19, 0.1, 0], tail: [0.19, -0.15, 0]{radius} }}, {{ name: \"tip\", parent: \"wing\", tail: [0.19, -0.2, 0], radius: 0 }}])");
        evaluate(&crate::kernel::recipe::run(&text, &Default::default()).unwrap(), &mut Default::default()).unwrap().0.skeleton.unwrap()
    };
    let moved = |s: &crate::kernel::model::Skeleton| s.weights[&0].iter().flatten().filter(|w| w.1 > 0. && w.0 > 0).count();
    assert!(moved(&built("")) > 100);
    let still = built(", radius: 0");
    assert_eq!(moved(&still), 0);
    assert!(still.loose.is_empty());
    assert!(still.weights[&1].iter().all(|w| w[0] == (1, 1.)));
}
