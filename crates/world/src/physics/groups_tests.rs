//! A tick leaves out the groups that rest. No result may show that: a world
//! must equal its twin that visits every body in every tick.
use super::memory_tests::restless;
use super::*;
use crate::plugin::services::{WaterField, WaterSurfaceSample};
use std::collections::{BTreeMap, BTreeSet};

/// Step a world and a copy that leaves nothing out.
fn step_twin(w: &mut Physics, t: &Terrain, level: f32, tick: u32, field: Option<&dyn WaterField>, what: &str) {
    let mut twin = restless(w);
    let divided = w.0.groups().is_some();
    let expected = twin.step_at_with_water(t, level, tick, field);
    let done = w.step_at_with_water(t, level, tick, field);
    assert_eq!((&done, &expected), (&Ok(()), &Ok(())), "{what}, tick {tick}");
    // An error in a tick with groups left out leads to a full one. That must
    // not hide a mistake here.
    let kept = w.0.groups().is_some() || !divided;
    assert!(kept || !what.starts_with("touch"), "{what}, tick {tick}: gave up the groups");
    if *w != twin {
        for ((id, a), b) in w.poses().zip(twin.poses().map(|(_, b)| b)) {
            assert_eq!(a, b, "{what}, tick {tick}, body {id}");
        }
        assert_eq!(w.events(), twin.events(), "{what}, tick {tick}");
    }
    assert_eq!(crate::fingerprint(w), crate::fingerprint(&twin), "{what}, tick {tick}");
}

fn left_out(w: &Physics, id: &str) -> bool {
    w.0.groups().is_some_and(|g| g.leaves_out(id))
}
fn count_left_out(w: &Physics) -> usize {
    w.poses().filter(|(id, _)| left_out(w, id)).count()
}
fn link(a: &str, b: &str, kind: JointKind) -> Joint {
    Joint { id: Some(format!("{a}.{b}")), a: a.into(), b: b.into(), anchor_a: [0.; 3], anchor_b: [0.; 3], kind, contacts: false, ..Joint::default() }
}

/// Remove every joint of the bodies that `gone` picks.
fn cut_loose(w: &mut Physics, gone: impl Fn(&String) -> bool) {
    for j in (0..w.config().joints.len()).rev() {
        let Joint { a, b, .. } = &w.config().joints[j];
        if gone(a) || gone(b) {
            w.remove_joint(j).unwrap();
        }
    }
}

/// Many separate groups of every kind around a ball that never stops. The IDs
/// mix static, resting and moving bodies, so that every index moves when some
/// of them are left out.
fn yard() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for k in 0..8u8 {
        let x = f32::from(k) * 2. - 7.;
        for level in 0..=k % 3 {
            put(&mut w, &format!("{level}stack{k}"), body(cube(0.25, 0.25, 0.25)), [x, 0.26 + f32::from(level) * 0.51, -4.]);
        }
    }
    put(&mut w, "table", solid(cube(1., 0.1, 1.)), [-6., 1., 0.]);
    put(&mut w, "cup", body(sphere(0.15)), [-6., 1.26, 0.]);
    put(&mut w, "tray", body(cube(0.3, 0.1, 0.3)), [-5.4, 1.21, 0.5]);
    put(&mut w, "lift", Body { kind: BodyKind::Kinematic, ..body(cube(1., 0.1, 1.)) }, [-2., 1., 0.]);
    put(&mut w, "cargo", body(cube(0.2, 0.2, 0.2)), [-2., 1.31, 0.4]);
    put(&mut w, "rider", Body { frame: Some("lift".into()), ..body(cube(0.2, 0.2, 0.2)) }, [-2., 1.31, -0.4]);
    put(&mut w, "pallet", Body { kind: BodyKind::Kinematic, ..body(cube(1., 0.1, 1.)) }, [10., 1., 0.]);
    put(&mut w, "sack", body(cube(0.2, 0.2, 0.2)), [10., 1.31, 0.4]);
    put(&mut w, "broom", Body { kind: BodyKind::Kinematic, ..body(cube(0.1, 0.1, 0.5)) }, [-9., 0.2, -4.]);
    put(&mut w, "hook", solid(cube(0.1, 0.1, 0.1)), [2., 3., 0.]);
    for (k, id) in ["bell", "Bell", "clapper"].into_iter().enumerate() {
        put(&mut w, id, body(sphere(0.15)), [2., 2.5 - k as f32 * 0.5, 0.]);
    }
    for (a, b) in [("bell", "hook"), ("Bell", "bell"), ("clapper", "Bell")] {
        w.add_joint(link(a, b, JointKind::Rope { length: 0.5 })).unwrap();
    }
    put(&mut w, "zone", Body { sensor: true, ..solid(cube(1.5, 1., 1.5)) }, [6., 0.5, 0.]);
    put(&mut w, "caller", body(cube(0.3, 0.3, 0.3)), [6., 0.31, 0.]);
    put(&mut w, "cork", Body { buoyancy: 0.6, ..body(cube(0.2, 0.2, 0.2)) }, [6., 0.21, 4.]);
    put(&mut w, "post", solid(cube(0.2, 1., 0.2)), [3., 1., 4.]);
    put(&mut w, "a_ball", Body { can_sleep: false, velocity: [1.2, 0., 0.9], linear_damping: 0., ..body(sphere(0.3)) }, [-8., 0.3, 2.5]);
    w
}

struct Swell;
impl WaterField for Swell {
    fn sample(&self, at: glam::Vec3, seconds: f32) -> Option<WaterSurfaceSample> {
        let height = 0.6 * (seconds * 0.7 + at.x * 0.2).sin();
        Some(WaterSurfaceSample { height, normal: glam::Vec3::Y, density: 1., drag: 2.5, kind: 1, ..Default::default() })
    }
}

/// Everything that may wake a group, at random and on several thread counts.
#[test]
fn no_result_shows_which_groups_are_left_out() {
    let _turn = thread_turn();
    let mut woken = BTreeMap::<&str, usize>::new();
    let mut writes = BTreeMap::<&str, usize>::new();
    let (mut idle, mut broken) = (0, 0);
    for (threads, seed) in [(1, 1u32), (3, 2), (8, 3), (16, 4), (1, 5), (8, 6), (1, 7), (3, 8), (1, 9), (3, 10), (8, 11), (16, 12)] {
        crate::physics::set_threads(threads);
        // In the last worlds joints come, go and switch all the time.
        let (jointed, pause) = if seed > 8 { (true, 5) } else { (false, 8) };
        let (mut w, mut t, mut level) = (yard(), Terrain { water: crate::Water::Sea, ..Default::default() }, -2f32);
        let mut state = seed;
        let mut roll = |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % n
        };
        let mut past = vec![];
        for tick in 1..=600u32 {
            let far = w.poses().filter(|(_, p)| p.translation.iter().any(|x| x.abs() > 60.)).map(|(id, _)| id.to_owned());
            for id in far.collect::<Vec<_>>() {
                cut_loose(&mut w, |other| *other == id);
                w.remove(&id).unwrap();
            }
            let ids = w.poses().map(|(id, _)| id.to_owned()).collect::<Vec<_>>();
            // Rather a body that is left out, as those are what this is about.
            let out = ids.iter().filter(|id| left_out(&w, id)).cloned().collect::<Vec<_>>();
            let from = if out.is_empty() || roll(4) == 0 { &ids } else { &out };
            let id = &from[roll(from.len())];
            let (kind, pose) = (w.body(id).unwrap().kind, w.pose(id).unwrap().clone());
            let [x, y, z] = pose.translation;
            let plate = ["lift", "pallet"][roll(2)];
            let small = |r: usize| r as f32 * 0.4 - 0.8;
            let mut field: Option<&dyn WaterField> = None;
            // A broom goes back and forth through the stacks.
            if tick % 200 == 60 {
                let there = w.pose("broom").unwrap().translation[0] > 0.;
                w.apply("broom", BodyAction::Velocity([if there { -5. } else { 5. }, 0., 0.])).unwrap();
            }
            let grouped = w.0.groups().is_some();
            let joints = w.config().joints.len();
            let what = if tick < 60 || tick % pause != 0 { "touch" } else {
                match (if jointed && roll(2) == 0 { 25 + roll(8) } else { roll(25) }, kind) {
                    (0, BodyKind::Dynamic) => {
                        w.apply(id, BodyAction::Force([small(roll(5)) * 30., 40., 0.])).unwrap();
                        "force"
                    }
                    (1, BodyKind::Dynamic) => {
                        w.apply(id, BodyAction::Impulse([small(roll(5)), 1., small(roll(5))])).unwrap();
                        "impulse"
                    }
                    (2 | 3, BodyKind::Dynamic) => {
                        w.apply(id, BodyAction::Teleport { translation: [small(roll(5)) * 8., y + 0.6, z], rotation: pose.rotation }).unwrap();
                        "teleport"
                    }
                    (4, _) => {
                        w.apply(id, BodyAction::Enabled(!pose.enabled)).unwrap();
                        "enable or disable"
                    }
                    (5, _) => {
                        // Drop what lies on something, or cut a rope.
                        let id = ["table", "lift", "0stack2", "0stack5", "post"][roll(5)];
                        if w.pose(id).is_some() && w.remove(id).is_ok() { "remove a support" } else { "touch" }
                    }
                    (6, _) if w.pose(plate).is_some_and(|p| p.enabled) => {
                        let [x, y, z] = w.pose(plate).unwrap().translation;
                        let translation = [x + small(roll(5)) * 0.1, y + 0.05, z];
                        w.apply(plate, BodyAction::KinematicTarget { translation, rotation: IDENTITY }).unwrap();
                        "move a platform"
                    }
                    (7, _) if w.pose(plate).is_some_and(|p| p.enabled) => {
                        let request = CharacterMove { displacement: [0.05, 0., 0.02], ..Default::default() };
                        w.apply(plate, BodyAction::MoveAndSlide(request)).unwrap();
                        "walk"
                    }
                    (8, BodyKind::Dynamic) if pose.enabled => {
                        w.apply(id, BodyAction::Wheel(Wheel { stiffness: 900., damping: 60., ..Default::default() })).unwrap();
                        "wheel"
                    }
                    (9, _) if joints > 0 => {
                        let j = roll(joints);
                        let length = 0.3 + roll(3) as f32 * 0.15;
                        let length = if jointed { (length + 0.5) * w.joint_reading(j).unwrap().separation.max(0.1) } else { length };
                        w.retune(j, JointKind::Rope { length }).unwrap();
                        "joint"
                    }
                    (10, _) => {
                        t.elevation = [0., 0.05, -0.1][roll(3)];
                        "ground"
                    }
                    (11, _) => {
                        level = [-2., 0.3, 0.8][roll(3)];
                        "water level"
                    }
                    (12, _) => {
                        let bullet = Body { velocity: [(x + 9.) * 6., 0.5, z * 6.], ccd: roll(2) == 0, ..body(sphere(0.06)) };
                        let _ = w.insert(&format!("{}bullet{tick}", roll(3)), &bullet, [-9., y, 0.], IDENTITY);
                        "shoot"
                    }
                    (13, _) => {
                        w.set_gravity([0., [-9.81, -7.][roll(2)], 0.]).unwrap();
                        "gravity"
                    }
                    (14, _) if !past.is_empty() => {
                        w = Physics::clone(&past[roll(past.len())]);
                        "jump back"
                    }
                    (15, _) if kind != BodyKind::Static && w.pose("lift").is_some() && id != "lift" => {
                        let to = pose.frame.is_none().then(|| "lift".to_owned());
                        w.apply(id, BodyAction::Frame(to)).unwrap();
                        "frame"
                    }
                    (16 | 17, _) => {
                        // Next to a body, through it or under it, and perhaps more at once.
                        for k in 0..=roll(3) {
                            let part = Body { sensor: roll(5) == 0, enabled: roll(6) != 0, ..solid(cube(0.4, 0.2, 0.4)) };
                            let at = [x + small(roll(5)), y - 0.4 + small(roll(3)), z + k as f32 * 0.5];
                            w.insert(&format!("{}wall{tick}_{k}", roll(3)), &part, at, IDENTITY).unwrap();
                        }
                        "build"
                    }
                    (18, _) => {
                        for k in 0..=roll(3) {
                            let at = [x + small(roll(5)), y + 0.8 + k as f32 * 0.6, z];
                            w.insert(&format!("{}crate{tick}_{k}", roll(3)), &body(cube(0.2, 0.2, 0.2)), at, IDENTITY).unwrap();
                        }
                        "drop"
                    }
                    (19, _) => {
                        // Several at once, and new ones have come since the last tick.
                        put(&mut w, &format!("{}late{tick}", roll(3)), body(sphere(0.2)), [x, y + 1., z]);
                        let some = ids.iter().filter(|id| id.contains(['_', '1']) || *id == "table").filter(|_| roll(3) == 0);
                        let some = some.cloned().collect();
                        cut_loose(&mut w, |id| BTreeSet::contains(&some, id));
                        w.remove_many(&some).unwrap();
                        "remove many"
                    }
                    (20, _) if kind != BodyKind::Kinematic && !w.config().joints.iter().any(|j| [&j.a, &j.b].contains(&id)) => {
                        // Another body under the same ID, somewhere near.
                        let next = Body { kind: [BodyKind::Static, BodyKind::Dynamic][roll(2)], ..body(cube(0.3, 0.1, 0.3)) };
                        assert!(w.replace_own(id, Some(&next), [x + small(roll(5)), y, z], pose.rotation).unwrap());
                        "replace"
                    }
                    (21, _) => {
                        w.inherit_motion(id, &pose, [x, y + 0.2, z + 0.1], pose.rotation, kind == BodyKind::Static).unwrap();
                        "take over"
                    }
                    (22 | 23, _) => {
                        let group = Some(roll(2) as u32 * 7);
                        w.apply(id, BodyAction::CollisionFilter { layer: None, mask: None, group }).unwrap();
                        "filter"
                    }
                    (25 | 26, _) if joints > 0 => {
                        let j = roll(joints);
                        let on = w.config().joints[j].enabled;
                        w.set_joint_enabled(j, !on).unwrap();
                        "switch a joint"
                    }
                    (27 | 28, BodyKind::Dynamic) => {
                        // Perhaps several, also to bodies that came since the last tick.
                        put(&mut w, &format!("{}knot{tick}", roll(3)), Body { kind: [BodyKind::Static, BodyKind::Dynamic][roll(2)], ..body(sphere(0.1)) }, [x, y + 1., z]);
                        let ids = w.poses().map(|(id, _)| id.to_owned()).filter(|other| other != id).collect::<Vec<_>>();
                        for k in 0..=roll(3) {
                            let other = &ids[roll(ids.len())];
                            let ends = if roll(2) == 0 { (id, other) } else { (other, id) };
                            // Slack or a little tight. One that is far too short flings its bodies away.
                            let at = [ends.0, ends.1].map(|id| vec(w.pose(id).unwrap().translation));
                            let length = (at[0].distance(at[1]) as f32).max(0.1) * (0.9 + roll(3) as f32 * 0.1);
                            let joint = link(ends.0, ends.1, JointKind::Rope { length });
                            w.add_joint(Joint { id: Some(format!("tie{tick}_{k}")), contacts: roll(2) == 0, enabled: roll(4) != 0, ..joint }).unwrap();
                        }
                        "add a joint"
                    }
                    (29 | 30, _) if joints > 0 => {
                        w.remove_joint(roll(joints)).unwrap();
                        "remove a joint"
                    }
                    (31, _) if joints > 0 => {
                        let Joint { id, contacts, .. } = w.config().joints[roll(joints)].clone();
                        w.tune(&id.unwrap(), &serde_json::json!({"contacts": !contacts})).unwrap();
                        "contacts of a joint"
                    }
                    (32, _) if joints > 0 => {
                        // Tight enough to break in this tick, if it is on.
                        let j = roll(joints);
                        let length = w.joint_reading(j).unwrap().separation.max(0.1) * 0.9;
                        let id = w.config().joints[j].id.clone().unwrap();
                        w.tune(&id, &serde_json::json!({"length": length, "breakForce": 0.001})).unwrap();
                        "break a joint"
                    }
                    _ => {
                        field = Some(&Swell);
                        "water field"
                    }
                }
            };
            let whole = ["ground", "water level", "gravity", "jump back", "water field"];
            assert!(w.0.groups().is_some() || !grouped || whole.contains(&what), "{what} {id}, tick {tick}: forgot the groups");
            if grouped && what.ends_with("a joint") {
                *writes.entry(what).or_default() += 1;
            }
            if tick % 97 == 0 {
                past.push(w.clone());
            }
            let slept = out.iter().filter(|id| w.pose(id).is_some_and(|p| p.sleeping)).cloned().collect::<Vec<_>>();
            step_twin(&mut w, &t, level, tick, field, &format!("{what} {id}, seed {seed}, {threads} threads"));
            broken += w.broken_joints().len();
            if slept.iter().any(|id| !w.pose(id).unwrap().sleeping) {
                *woken.entry(what).or_default() += 1;
            }
            idle += count_left_out(&w);
        }
    }
    crate::physics::set_threads(0);
    println!("{woken:?}, {idle} left out, {writes:?}, {broken} joints broke");
    assert!(writes.len() == 5 && writes.values().all(|&n| n >= 5) && broken >= 5, "{writes:?}, {broken} joints broke");
    assert!(idle > 20_000, "only {idle} bodies left out");
    let causes = ["touch", "joint", "force", "impulse", "teleport", "enable or disable", "remove a support", "ground", "water level", "move a platform", "wheel", "drop", "remove many", "replace", "take over", "filter"];
    assert!(causes.iter().all(|cause| woken.get(cause).is_some_and(|&n| n >= 1)), "{woken:?}");
    assert!(woken["touch"] >= 10, "{woken:?}");
}

/// Boxes in a row that rest, and one that never sleeps far away from them.
fn row(count: u8) -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for k in 0..count {
        put(&mut w, &format!("box{k:02}"), body(cube(0.25, 0.25, 0.25)), [f32::from(k), 0.26, 0.]);
    }
    put(&mut w, "restless", Body { can_sleep: false, ..body(sphere(0.2)) }, [0., 0.2, 40.]);
    w
}
fn run(w: &mut Physics, ticks: u32, what: &str) {
    for _ in 0..ticks {
        let tick = w.0.water_tick.unwrap_or(0) + 1;
        step_twin(w, &Terrain::default(), 0., tick, None, what);
    }
}

#[test]
fn a_tick_visits_only_what_moves_and_what_is_near() {
    let _turn = thread_turn();
    let mut w = row(20);
    run(&mut w, 120, "touch");
    assert_eq!(count_left_out(&w), 20);
    // They are part of the world as before.
    assert!(w.events().iter().filter(|e| e.phase == ContactPhase::Stay && e.b == GROUND_ID).count() == 21);
    let down = PhysicsQuery::Ray { origin: [7., 3., 0.], direction: [0., -1., 0.], distance: 5., filter: QueryFilter::default() };
    assert_eq!(w.query(&Terrain::default(), &down).unwrap()[0].id, "box07");
    // An action wakes one group, and later that rests again.
    w.apply("box07", BodyAction::Impulse([0., 1., 0.])).unwrap();
    assert_eq!(count_left_out(&w), 19);
    run(&mut w, 5, "touch");
    assert!(count_left_out(&w) == 19 && !w.pose("box07").unwrap().sleeping);
    run(&mut w, 300, "touch");
    assert_eq!(count_left_out(&w), 20);
    // A copy leaves out the same. A saved world finds the groups anew.
    assert_eq!(count_left_out(&w.clone()), 20);
    let mut loaded: Physics = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
    assert_eq!((count_left_out(&loaded), &loaded), (0, &w));
    run(&mut loaded, 30, "touch");
    assert_eq!(count_left_out(&loaded), 20);
}

/// Streamed regions bring bodies and take them away. What rests elsewhere does
/// not notice, however long that goes on.
#[test]
fn bodies_come_and_go_beside_what_rests() {
    let _turn = thread_turn();
    let mut w = row(20);
    run(&mut w, 120, "touch");
    let far = |k: u32| [k as f32 * 0.7, 0.26, -30.];
    // Static ones take no part unless something moves near them. One that
    // stands on a box brings in that box alone.
    put(&mut w, "a_wall", solid(cube(0.3, 0.3, 0.3)), far(0));
    put(&mut w, "z_wall", solid(cube(0.3, 0.3, 0.3)), [7., 0.8, 0.]);
    put(&mut w, "box07b", body(cube(0.25, 0.25, 0.25)), far(4));
    w.apply("box07b", BodyAction::Enabled(false)).unwrap();
    let boxes = |w: &Physics| (0..20).filter(|k| left_out(w, &format!("box{k:02}"))).count();
    assert!(boxes(&w) == 19 && left_out(&w, "a_wall") && !left_out(&w, "box07"));
    run(&mut w, 5, "touch");
    assert!(boxes(&w) == 19 && left_out(&w, "a_wall") && !left_out(&w, "box07"));
    // Casts see it all at once, before the next tick too.
    let hit = |w: &Physics, x: f32, z: f32| {
        let down = PhysicsQuery::Ray { origin: [x, 3., z], direction: [0., -1., 0.], distance: 2.95, filter: QueryFilter::default() };
        let cache = FrameQueries::default();
        cache.expect(64);
        let hits = w.query(&Terrain::default(), &down).unwrap();
        assert_eq!(cache.cast(w, &Terrain::default(), &down).unwrap(), hits);
        hits.first().map(|h| h.id.clone())
    };
    let names = BTreeSet::from(["a_wall".to_owned(), "box07".to_owned()]);
    w.remove_many(&names).unwrap();
    put(&mut w, "a_wall", solid(cube(0.3, 0.3, 0.3)), far(2));
    put(&mut w, "c_wall", solid(cube(0.3, 0.3, 0.3)), far(6));
    let seen = |w: &Physics| [(0., -30.), (1.4, -30.), (4.2, -30.), (7., 0.), (8., 0.)].map(|(x, z)| hit(w, x, z));
    let expected = [None, Some("a_wall"), Some("c_wall"), Some("z_wall"), Some("box08")].map(|id| id.map(str::to_owned));
    assert_eq!(seen(&w), expected);
    run(&mut w, 1, "touch");
    assert_eq!(seen(&w), expected);
    // A body that rides takes part with what it rides on.
    w.apply("box03", BodyAction::Frame(Some("box12".into()))).unwrap();
    assert!(!left_out(&w, "box03") && !left_out(&w, "box12") && left_out(&w, "box04"));
    run(&mut w, 400, "touch");
    // The mistake is reported, although only a full tick looks for it.
    let mut wrong = w.clone();
    wrong.apply("box12", BodyAction::Frame(Some("box13".into()))).unwrap();
    assert!(wrong.step(&Terrain::default(), 0.).unwrap_err().contains("cannot itself ride"));
    w.apply("box03", BodyAction::Frame(None)).unwrap();
    run(&mut w, 400, "touch");

    for k in 0..600u32 {
        let (new, old) = (k % 7, (k + 3) % 7);
        if w.pose(&format!("n{old}")).is_some() {
            w.remove(&format!("n{old}")).unwrap();
        }
        let name = format!("n{new}");
        if w.pose(&name).is_none() {
            put(&mut w, &name, if k % 2 == 0 { body(sphere(0.2)) } else { solid(cube(0.2, 0.2, 0.2)) }, far(new));
        }
        run(&mut w, 1, "come and go");
        assert!(left_out(&w, "box15"), "{k}");
        // Without a new search now and then, every tick would add to this.
        assert!(w.0.groups().is_some_and(|g| g.size() < 200), "{k}");
    }
}

/// A wall that breaks gets another shape, and may get its own back.
#[test]
fn a_body_with_another_shape_wakes_only_what_it_touches() {
    let _turn = thread_turn();
    let mut w = row(20);
    let on_box = [7., 0.8, 0.];
    put(&mut w, "far_wall", solid(cube(0.3, 0.3, 0.3)), [0., 0.3, -30.]);
    put(&mut w, "wall", solid(cube(0.3, 0.3, 0.3)), on_box);
    run(&mut w, 120, "touch");
    let boxes = |w: &Physics| (0..20).filter(|k| left_out(w, &format!("box{k:02}"))).count();
    assert_eq!(boxes(&w), 20);
    let (own, broken) = (solid(cube(0.3, 0.3, 0.3)), solid(cube(0.1, 0.3, 0.3)));
    // Nothing touches the wall far away.
    assert!(w.replace_own("far_wall", Some(&broken), [0., 0.3, -30.], IDENTITY).unwrap());
    assert_eq!(boxes(&w), 20);
    run(&mut w, 1, "touch");
    w.return_own("far_wall", Some(&own), [0., 0.3, -30.], IDENTITY).unwrap();
    assert_eq!(boxes(&w), 20);
    run(&mut w, 1, "touch");
    assert!(w.replace_own("far_wall", None, [0.; 3], IDENTITY).unwrap());
    assert_eq!(boxes(&w), 20);
    run(&mut w, 1, "touch");
    // The other one stands on a box.
    assert!(w.replace_own("wall", Some(&broken), on_box, IDENTITY).unwrap());
    assert!(boxes(&w) == 19 && !left_out(&w, "box07"));
    run(&mut w, 300, "touch");
    assert_eq!(boxes(&w), 20);
    w.return_own("wall", Some(&own), on_box, IDENTITY).unwrap();
    assert!(boxes(&w) == 19 && !left_out(&w, "box07"));
    run(&mut w, 300, "touch");
    assert_eq!((boxes(&w), w.shape_version("wall"), w.piece_owner("wall")), (20, 2, None));
}

/// A body so fast that it leaves the padding of its bounds, with every choice
/// of which side asks for swept tests.
#[test]
fn a_fast_body_hits_what_was_left_out() {
    let _turn = thread_turn();
    for (ccd, target_ccd) in [(true, false), (false, true), (true, true), (false, false)] {
        for wall in [false, true] {
            let what = format!("touch, bullet {ccd}, target {target_ccd}, wall {wall}");
            let mut w = row(3);
            let plate = Body { ccd: target_ccd, ..body(cube(0.1, 0.3, 0.3)) };
            let kind = if wall { BodyKind::Static } else { BodyKind::Dynamic };
            put(&mut w, "plate", Body { kind, ..plate }, [20., 0.31, 0.]);
            put(&mut w, "bullet", Body { ccd, can_sleep: false, ..body(sphere(0.1)) }, [0., 0.1, 30.]);
            run(&mut w, 200, &what);
            assert_eq!(count_left_out(&w), 4, "{what}");
            // 120 m/s are 2 m a tick.
            let plate_x = w.pose("plate").unwrap().translation[0];
            w.apply("bullet", BodyAction::Teleport { translation: [14.4, 0.4, 0.], rotation: IDENTITY }).unwrap();
            w.apply("bullet", BodyAction::Velocity([120., 0., 0.])).unwrap();
            run(&mut w, 6, &what);
            let through = w.pose("bullet").unwrap().translation[0] > 22. && w.pose("plate").unwrap().translation[0] == plate_x;
            assert_eq!(through, !ccd && !target_ccd, "{what}");
        }
    }
}

/// A wheel stands on a body without touching it as a collider does.
#[test]
fn a_wheel_wakes_the_raft_it_stands_on() {
    let _turn = thread_turn();
    let mut w = row(3);
    put(&mut w, "raft", body(cube(1., 0.2, 1.)), [10., 0.21, 0.]);
    put(&mut w, "cart", Body { can_sleep: false, ..body(cube(0.3, 0.1, 0.3)) }, [10., 5., 6.]);
    run(&mut w, 150, "touch");
    assert!(left_out(&w, "raft"));
    w.apply("cart", BodyAction::Teleport { translation: [10.8, 1., 0.], rotation: IDENTITY }).unwrap();
    let wheel = Wheel { stiffness: 3000., ..Default::default() };
    w.apply("cart", BodyAction::Wheel(wheel)).unwrap();
    run(&mut w, 1, "touch");
    assert_eq!(w.pose("cart").unwrap().wheels[0].hit.as_ref().unwrap().id, "raft");
    assert!(!left_out(&w, "raft") && !w.pose("raft").unwrap().sleeping);
}

/// Water in the hold of a ship, one metre above its middle.
struct Hold;
impl WaterField for Hold {
    fn sample(&self, _: glam::Vec3, _: f32) -> Option<WaterSurfaceSample> {
        None
    }
    fn sample_for_body(&self, _: glam::Vec3, _: f32, _: Option<&str>, deck: Option<&dyn Fn(&str) -> Option<(glam::Vec3, glam::Quat)>>) -> Option<WaterSurfaceSample> {
        let (at, _) = deck?("ship")?;
        Some(WaterSurfaceSample { height: at.y + 1., normal: glam::Vec3::Y, density: 1., drag: 2.5, kind: 1, ..Default::default() })
    }
}

/// A water field may ask for the pose of any body, also of one left out.
#[test]
fn water_finds_the_deck_of_a_ship_at_rest() {
    let _turn = thread_turn();
    let mut w = row(3);
    put(&mut w, "ship", Body { center_of_mass: [0.1, 0.2, 0.], ..body(cube(1., 0.2, 1.)) }, [10., 0.21, 0.]);
    put(&mut w, "duck", Body { buoyancy: 3., can_sleep: false, ..body(sphere(0.2)) }, [10., 1.2, 9.]);
    for tick in 1..=200 {
        step_twin(&mut w, &Terrain::default(), 0., tick, Some(&Hold), "touch");
    }
    assert!(left_out(&w, "ship"));
    assert!(w.pose("duck").unwrap().translation[1] > 1.);
}

/// A rope pulls in the bodies at both its ends, and a platform what lies on it.
/// A rider keeps its platform in, as its place is computed anew at every impact.
#[test]
fn groups_hold_together_by_joints_frames_and_touch() {
    let _turn = thread_turn();
    let mut w = yard();
    run(&mut w, 200, "touch");
    assert!(["bell", "hook", "sack", "caller"].iter().all(|id| left_out(&w, id)));
    assert!(["rider", "lift", "cargo"].iter().all(|id| !left_out(&w, id)));
    w.apply("clapper", BodyAction::Impulse([0.3, 0., 0.])).unwrap();
    assert!(!left_out(&w, "bell") && left_out(&w, "caller"));
    run(&mut w, 100, "touch");
    w.apply("pallet", BodyAction::Velocity([0., 0.3, 0.])).unwrap();
    assert!(!left_out(&w, "sack") && left_out(&w, "caller"));
    run(&mut w, 60, "touch");
    assert!(w.pose("sack").unwrap().translation[1] > 1.5);
}

/// Casts look for resting bodies in the tree of what is left out, and for the
/// others in one of their own. Together they find what a look at all bodies
/// finds, also when an action has just woken a group.
#[test]
fn casts_find_what_rests_and_what_moves() {
    let _turn = thread_turn();
    let mut w = yard();
    put(&mut w, "guard", Body { kind: BodyKind::Kinematic, ..body(capsule(0.2, 0.4)) }, [-4., 0.61, 2.]);
    run(&mut w, 200, "touch");
    let t = Terrain::default();
    let check = |w: &Physics, what: &str| {
        assert!(w.0.groups().is_some(), "{what}");
        let cache = FrameQueries::default();
        cache.expect(64);
        let mut found = BTreeSet::new();
        for k in 0..42 * 21 {
            let at = [(k % 42) as f32 * 0.5 - 10., 0., (k / 42) as f32 * 0.5 - 5.];
            let filter = QueryFilter { sensors: k % 2 == 0, terrain: false, ..Default::default() };
            let down = PhysicsQuery::Ray { origin: [at[0], 6., at[2]], direction: [0., -1., 0.], distance: 7., filter: filter.clone() };
            let around = PhysicsQuery::Overlap { shape: sphere(0.6), translation: [at[0], 0.8, at[2]], rotation: IDENTITY, filter };
            for q in [down, around] {
                let hits = w.query(&t, &q).unwrap();
                assert_eq!(cache.cast(w, &t, &q).unwrap(), hits, "{what}, {q:?}");
                found.extend(hits.into_iter().map(|h| h.id));
            }
        }
        // So does the look at the world between two ticks.
        let (near, index) = (w.nearby(), w.query_index());
        for k in 0..42 * 21 {
            let at = [(k % 42) as f32 * 0.5 - 10., 0., (k / 42) as f32 * 0.5 - 5.];
            let filter = QueryFilter { sensors: k % 2 == 0, ..Default::default() };
            let (min, max) = ([at[0] - 0.4, 0.2, at[2] - 0.4], [at[0] + 0.4, 1.5, at[2] + 0.4]);
            let region = geometry::Bounds { min: vec(min), max: vec(max) };
            let touches = |(id, e): &(&String, &Entry)| {
                filter.admits(id, &e.body) && e.pose.enabled && geometry::Collider::from_entry(e).bounds_in(None).intersects(region)
            };
            let mut seen = vec![];
            near.within(min, max, &filter, |id, _, _| seen.push(id.to_owned()));
            seen.sort();
            assert_eq!(seen, w.0.bodies.iter().filter(touches).map(|(id, _)| id.clone()).collect::<Vec<_>>(), "{what}");
            let (mut one, mut all) = (vec![], vec![]);
            for id in &seen {
                near.faces_below(id, [[at[0], at[2]]].into_iter(), |k, p, n| one.push((id.clone(), k, p, n)));
            }
            index.vertical_faces(at[0], at[2], &filter, |id, p, n| all.push((id.to_owned(), 0, p, n)));
            all.retain(|f| seen.contains(&f.0));
            let key = |f: &(String, usize, [f32; 3], [f32; 3])| (f.0.clone(), f.2.map(f32::to_bits), f.3.map(f32::to_bits));
            one.sort_by_key(key);
            all.sort_by_key(key);
            assert_eq!(one, all, "{what}");
        }
        // A walk also asks where bodies will be at the end of the tick.
        for angle in 0..16 {
            let (z, x) = (f32::from(angle as u8) * 0.4).sin_cos();
            let request = CharacterMove { displacement: [x * 0.6, 0., z * 0.6], ..Default::default() };
            let walk = w.move_with_cache(&t, "guard", &request, Some(&cache)).unwrap();
            assert_eq!(walk, w.move_and_slide(&t, "guard", &request).unwrap(), "{what}");
        }
        assert_eq!(found.len(), w.len(), "{what}: {found:?}");
    };
    check(&w, "at rest");
    assert!(left_out(&w, "bell") && left_out(&w, "pallet") && left_out(&w, "guard"));
    w.apply("clapper", BodyAction::Impulse([0.3, 0., 0.])).unwrap();
    w.apply("pallet", BodyAction::Teleport { translation: [10., 1.4, 2.], rotation: IDENTITY }).unwrap();
    w.apply("lift", BodyAction::KinematicTarget { translation: [-3.3, 0.5, 1.6], rotation: IDENTITY }).unwrap();
    assert!(!left_out(&w, "bell") && !left_out(&w, "pallet") && left_out(&w, "caller"));
    check(&w, "just woken");
    run(&mut w, 5, "touch");
    check(&w, "moving");
}

/// Wheels feel a platform where it is, and not where it will be after the tick.
/// Several vehicles share a tree of their casts, which must not change that.
#[test]
fn many_vehicles_feel_what_each_feels_alone() {
    let _turn = thread_turn();
    let mut w = row(32);
    let carts = ["cart", "van"];
    put(&mut w, "deck", Body { kind: BodyKind::Kinematic, ..body(cube(2., 0.1, 2.)) }, [10., 1., 9.]);
    for (id, x) in carts.into_iter().zip([9.2, 10.8]) {
        put(&mut w, id, body(cube(0.3, 0.1, 0.3)), [x, 1.6, 9.]);
    }
    w.apply("deck", BodyAction::KinematicTarget { translation: [10., 1.2, 9.], rotation: IDENTITY }).unwrap();
    for id in carts {
        w.apply(id, BodyAction::Wheel(Wheel::default())).unwrap();
    }
    let t = Terrain::default();
    let plan = w.wheels(&t, &w.0.bodies.iter().collect::<Vec<_>>()).unwrap();
    for id in carts {
        assert_eq!(plan.contacts[id], w.wheel_contacts(&t, id, &[Wheel::default()]).unwrap());
        assert_eq!(plan.contacts[id][0].hit.as_ref().unwrap().id, "deck");
    }
}

/// A motor whose speed changes in every tick keeps its own group awake and no
/// other. Either end of its joint may be the static one.
#[test]
fn a_joint_that_is_tuned_wakes_its_own_group_only() {
    let _turn = thread_turn();
    let mut w = row(20);
    put(&mut w, "post", solid(cube(0.1, 0.1, 0.1)), [10., 2., 6.]);
    for (id, x) in [("door", 10.6), ("hatch", 9.4)] {
        put(&mut w, id, body(cube(0.4, 0.4, 0.05)), [x, 2., 6.]);
    }
    let motor = |speed: f32| JointKind::Hinge { axis_a: [0., 1., 0.], axis_b: [0., 1., 0.], motor_speed: speed, max_torque: 5., limits: None, spring: None };
    let ends = [("door", "post", [-0.6, 0., 0.], [0.; 3]), ("post", "hatch", [0.; 3], [0.6, 0., 0.])];
    for (a, b, anchor_a, anchor_b) in ends {
        w.add_joint(Joint { anchor_a, anchor_b, ..link(a, b, motor(0.)) }).unwrap();
    }
    run(&mut w, 200, "touch");
    assert!(left_out(&w, "door") && left_out(&w, "hatch") && count_left_out(&w) >= 22);
    for (joint, id, other) in [(0, "door", "hatch"), (1, "hatch", "door")] {
        let before = w.pose(id).unwrap().rotation;
        for tick in 0..40 {
            w.retune(joint, motor(1. + (tick % 5) as f32 * 0.1)).unwrap();
            assert!(!left_out(&w, id) && left_out(&w, "box07"));
            assert!(joint == 1 || left_out(&w, other));
            run(&mut w, 1, "touch");
        }
        assert!(quat(before).dot(quat(w.pose(id).unwrap().rotation)).abs() < 0.99, "{id} did not turn");
    }
    // Another kind of joint starts without the load of the old one.
    run(&mut w, 200, "touch");
    w.retune(0, JointKind::Rope { length: 0.7 }).unwrap();
    assert_eq!(w.0.joint_impulses[0], [0.; 6]);
    run(&mut w, 30, "touch");
}

type Write = fn(&mut Physics);

/// Two pairs of boxes between others in a row. The first pair has a rope, a
/// rope that is switched off holds the second, and `post` is static.
fn tied() -> Physics {
    let mut w = row(20);
    put(&mut w, "post", solid(cube(0.1, 0.1, 0.1)), [8., 1.5, 1.]);
    let rope = JointKind::Rope { length: 1.1 };
    w.add_joint(link("box02", "box03", rope.clone())).unwrap();
    w.add_joint(Joint { enabled: false, ..link("box05", "box06", rope) }).unwrap();
    w
}
/// Each write to a joint with the bodies that it concerns.
const WRITES: [(&str, Write, &[&str]); 8] = [
    ("switch on", |w| w.set_joint_enabled(1, true).unwrap(), &["box05", "box06"]),
    ("switch off", |w| w.set_joint_enabled(0, false).unwrap(), &["box02", "box03"]),
    ("off and on", |w| {
        w.set_joint_enabled(0, false).unwrap();
        w.set_joint_enabled(0, true).unwrap();
    }, &["box02", "box03"]),
    ("contacts", |w| w.tune("box02.box03", &serde_json::json!({"contacts": true})).unwrap(), &["box02", "box03"]),
    ("add", |w| assert_eq!(w.add_joint(link("box08", "post", JointKind::Rope { length: 1.7 })), Ok(2)), &["box08", "post"]),
    ("add to a new one", |w| {
        put(w, "box07b", solid(cube(0.1, 0.1, 0.1)), [9., 1.5, 1.]);
        w.add_joint(link("box07b", "box09", JointKind::Rope { length: 1.7 })).unwrap();
    }, &["box09"]),
    // Pulled tight, this one breaks in the next tick.
    ("break", |w| {
        w.tune("box02.box03", &serde_json::json!({"length": 0.9, "breakForce": 0.001})).unwrap();
    }, &["box02", "box03"]),
    ("remove", |w| drop(w.remove_joint(0).unwrap()), &["box02", "box03"]),
];

#[test]
fn a_joint_that_comes_goes_or_switches_wakes_only_its_ends() {
    let _turn = thread_turn();
    for (what, write, ends) in WRITES {
        let mut w = tied();
        run(&mut w, 120, "touch");
        let all = count_left_out(&w);
        write(&mut w);
        run(&mut w, 1, &format!("touch, {what}"));
        assert_eq!(w.broken_joints().len(), usize::from(what == "break"), "{what}");
        for (id, _) in w.poses().filter(|(id, _)| id.starts_with("box")) {
            assert_eq!(left_out(&w, id), !ends.contains(&id) && id != "box07b", "{what}, {id}");
        }
        // The others rest on, and so do these when the groups are found anew.
        run(&mut w, 400, &format!("touch, {what}"));
        assert!(count_left_out(&w) >= all, "{what}");
        // The groups found then know which joints there are.
        w.apply(ends[0], BodyAction::Enabled(true)).unwrap();
        for j in (0..w.config().joints.len()).rev() {
            w.retune(j, JointKind::Rope { length: 0.9 }).unwrap();
            run(&mut w, 3, &format!("touch, {what}, tune {j}"));
        }
        while !w.config().joints.is_empty() {
            w.remove_joint(0).unwrap();
            run(&mut w, 3, &format!("touch, {what}, empty"));
        }
        assert!(left_out(&w, "box15"), "{what}");
    }
}

/// What rests is no part of the state. So a world that is saved and loaded, or
/// taken back to a copy, right after a joint changed goes on as the first did.
#[test]
fn a_saved_world_goes_on_after_a_joint_changed() {
    let _turn = thread_turn();
    let t = Terrain::default();
    for (what, write, _) in WRITES {
        let mut digests = vec![];
        for threads in [1, 3, 8, 16] {
            crate::physics::set_threads(threads);
            let mut w = tied();
            for _ in 0..120 {
                w.step(&t, 0.).unwrap();
            }
            assert!(count_left_out(&w) >= 20, "{what}");
            write(&mut w);
            // Before the change takes effect, after its first tick, and a little later.
            for ticks in [0, 1, 3] {
                for _ in 0..ticks {
                    w.step(&t, 0.).unwrap();
                }
                w.validate().unwrap();
                let (mut kept, text) = (w.clone(), serde_json::to_string(&w).unwrap());
                let mut loaded: Physics = serde_json::from_str(&text).unwrap();
                assert!(loaded.0.groups().is_none() && w.0.groups().is_some(), "{what}");
                for tick in 0..90 {
                    w.step(&t, 0.).unwrap();
                    loaded.step(&t, 0.).unwrap();
                    assert_eq!(crate::fingerprint(&w), crate::fingerprint(&loaded), "{what}, {threads} threads, tick {tick}");
                }
                let end = crate::fingerprint(&w);
                w = kept.clone();
                for _ in 0..90 {
                    kept.step(&t, 0.).unwrap();
                }
                assert_eq!(crate::fingerprint(&kept), end, "{what}, {threads} threads");
                digests.push((ticks, end));
            }
        }
        crate::physics::set_threads(0);
        assert!(digests.chunks(3).all(|d| *d == digests[..3]), "{what}: {digests:?}");
    }
}

#[test]
fn joints_are_tuned_together_or_not_at_all() {
    let mut w = yard();
    let rope = |length: f32| JointKind::Rope { length };
    let before = w.clone();
    assert!(w.retune_all(vec![(0, rope(0.7)), (1, rope(-1.))]).is_err());
    assert!(w.retune_all(vec![(0, rope(0.7)), (3, rope(0.7))]).is_err());
    assert_eq!(w, before);
    w.retune_all(vec![(0, rope(0.7)), (1, rope(0.8))]).unwrap();
    assert_eq!([&w.config().joints[0].kind, &w.config().joints[1].kind], [&rope(0.7), &rope(0.8)]);
}

/// A joint wakes its bodies without dropping the trees of the broad phase. A
/// copy starts without those trees, so it finds every pair anew.
#[test]
fn a_joint_wakes_a_pair_that_the_broad_phase_knows_as_asleep() {
    let _turn = thread_turn();
    // With one restless ball the tick finds groups. Without joints that end
    // the sleep of nothing else, a second world is told to forget them.
    for grouped in [true, false] {
        for contacts in [true, false] {
            let what = format!("touch, groups {grouped}, contacts {contacts}");
            let mut w = row(12);
            // The pair leans on nothing, but its weight rests on the ground
            // and the upper box on a neighbour that no joint names.
            put(&mut w, "left", body(cube(0.25, 0.25, 0.25)), [3., 0.25, 9.]);
            put(&mut w, "right", body(cube(0.25, 0.25, 0.25)), [3.6, 0.25, 9.]);
            put(&mut w, "lid", body(cube(0.5, 0.1, 0.25)), [3.3, 0.61, 9.]);
            let rod = |distance: f32| JointKind::Distance { distance, spring: None };
            let joint = w.add_joint(Joint { contacts, ..link("left", "right", rod(0.6)) }).unwrap();
            for _ in 0..200 {
                w.step(&Terrain::default(), 0.).unwrap();
            }
            for id in ["left", "right", "lid"] {
                assert!(w.pose(id).unwrap().sleeping, "{what}, {id}");
            }
            if !grouped {
                // A full tick fills the trees with the bodies asleep.
                w.0.forget();
                w.step(&Terrain::default(), 0.).unwrap();
                w.0.forget();
            }
            assert_eq!(w.0.groups().is_some(), grouped, "{what}");
            // The rod pulls the boxes together until they touch.
            for tick in 0..90u32 {
                if tick % 3 == 0 {
                    w.retune(joint, rod(0.598 - tick as f32 * 0.002)).unwrap();
                    assert!(!w.pose("left").unwrap().sleeping && !w.pose("right").unwrap().sleeping, "{what}");
                }
                let mut anew = w.clone();
                assert!(!anew.0.broad.is_initialized());
                anew.0.forget();
                anew.step(&Terrain::default(), 0.).unwrap();
                w.step(&Terrain::default(), 0.).unwrap();
                assert_eq!(w, anew, "{what}, tick {tick}");
                assert_eq!(crate::fingerprint(&w), crate::fingerprint(&anew), "{what}, tick {tick}");
                if !grouped {
                    w.0.forget();
                }
            }
            let gap = w.pose("right").unwrap().translation[0] - w.pose("left").unwrap().translation[0];
            assert!(gap < 0.53, "{what}: the rod did not pull, gap {gap}");
        }
    }
}
