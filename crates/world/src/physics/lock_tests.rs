//! A locked actor is an immovable body for the tick. The joints between two of
//! them, or between one and a static body, then have no end that can move.
use super::*;
use std::collections::BTreeSet;

fn link(a: &str, b: &str, anchor_a: [f32; 3], anchor_b: [f32; 3], kind: JointKind) -> Joint {
    Joint { id: Some(format!("{a}-{b}")), a: a.into(), b: b.into(), anchor_a, anchor_b, kind, contacts: false, ..Joint::default() }
}

fn locks(actors: &[&str]) -> crate::Locks {
    crate::Locks { actors: actors.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>(), ..Default::default() }
}

const LOCKED: [&str; 6] = ["bob", "cargo", "door", "drawer", "flag", "weight"];

/// A driven door on a static frame, a drawer against its stop, two weights on
/// ropes under a hook, a flag on a pole by a cone and a load on a moving lift.
/// Loose boxes and pendulums give the solver islands to share out.
fn mechanisms() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for (id, at) in [("frame", [0., 2., 0.]), ("hook", [4., 5., 0.]), ("pole", [8., 4., 0.])] {
        put(&mut w, id, solid(cube(0.1, 0.1, 0.1)), at);
    }
    put(&mut w, "door", body(cube(0.5, 1., 0.05)), [0.6, 2., 0.]);
    put(&mut w, "drawer", body(cube(0.2, 0.1, 0.2)), [0., 3., 0.]);
    put(&mut w, "weight", body(sphere(0.2)), [4.3, 4., 0.]);
    put(&mut w, "bob", body(sphere(0.3)), [4.6, 3., 0.]);
    put(&mut w, "flag", body(cube(0.5, 0.1, 0.02)), [8.6, 4., 0.]);
    let lift = Body { kind: BodyKind::Kinematic, velocity: [0., 0.2, 0.], ..body(cube(1., 0.1, 1.)) };
    put(&mut w, "lift", lift, [12., 1., 0.]);
    put(&mut w, "cargo", body(cube(0.2, 0.2, 0.2)), [12.3, 0.5, 0.]);
    let up = [0., 1., 0.];
    let mut joints = vec![
        link("door", "frame", [-0.6, 0., 0.], [0.; 3], JointKind::Hinge {
            axis_a: up, axis_b: up, motor_speed: 1.5, max_torque: 5., limits: Some([-0.8, 0.8]), spring: None,
        }),
        link("drawer", "frame", [0.; 3], [0., 1., 0.], JointKind::Slider {
            axis_b: up, rotation: IDENTITY, limits: Some([-0.3, 0.3]), motor_speed: 0., max_force: 0., spring: None,
        }),
        link("weight", "hook", [0.; 3], [0.; 3], JointKind::Rope { length: 1.1 }),
        link("weight", "bob", [0.; 3], [0.; 3], JointKind::Rope { length: 1. }),
        link("flag", "pole", [-0.6, 0., 0.], [0.; 3], JointKind::ConeTwist {
            axis_a: [1., 0., 0.], axis_b: [1., 0., 0.], swing: 0.4, twist: Some([-0.2, 0.2]), spring: None, target: None,
        }),
        link("cargo", "lift", [0.; 3], [0., -0.1, 0.], JointKind::Rope { length: 0.5 }),
    ];
    for k in 0..8u8 {
        let x = f32::from(k) * 1.5;
        put(&mut w, &format!("loose{k}"), body(cube(0.2, 0.2, 0.2)), [x, 0.3, 5.]);
        let (top, ball) = (format!("top{k}"), format!("swing{k}"));
        put(&mut w, &top, solid(sphere(0.05)), [x, 3., 8.]);
        put(&mut w, &ball, body(sphere(0.2)), [x + 0.8, 3., 8.]);
        joints.push(link(&ball, &top, [-0.8, 0., 0.], [0.; 3], JointKind::Ball));
    }
    w.0.config.joints = joints;
    w.check_links().unwrap();
    w
}

/// The loads that the joints remember, in newton seconds.
fn loads(w: &Physics) -> Vec<f64> {
    w.0.joint_impulses.iter().map(|[x, y, z, ..]| vec([*x, *y, *z]).length()).collect()
}

fn play(threads: usize) -> Vec<String> {
    crate::physics::set_threads(threads);
    let t = Terrain::default();
    let (free, held) = (locks(&[]), locks(&LOCKED));
    let mut w = mechanisms();
    let mut digests = vec![];
    let mut before = w.clone();
    let mut load = vec![];
    for tick in 0..300 {
        let locked = (90..150).contains(&tick) || tick == 200;
        if tick == 90 {
            before = w.clone();
            load = loads(&w);
            assert!(load.iter().all(|l| *l > 0.005), "every joint carries a load: {load:?}");
        }
        w.step_locked(&t, 0., tick + 1, if locked { &held } else { &free }, None).unwrap();
        digests.push(crate::fingerprint(&w));
        if (90..150).contains(&tick) {
            for id in LOCKED {
                assert_eq!(w.pose(id), before.pose(id), "{id} moved while locked, tick {tick}");
            }
            // The joints of the locked actors come first.
            for (k, (now, then)) in loads(&w).iter().zip(&load).take(LOCKED.len()).enumerate() {
                assert!((now - then).abs() < 1e-3 * then, "joint {k} lost its load, tick {tick}: {then} -> {now}");
            }
        }
    }
    digests
}

#[test]
fn joints_between_locked_bodies_keep_their_load() {
    let _turn = thread_turn();
    let alone = play(1);
    let shared = play(8);
    crate::physics::set_threads(0);
    let differs = alone.iter().zip(&shared).position(|(a, b)| a != b);
    assert_eq!(differs, None, "first tick at which 1 and 8 threads differ");
}

/// Every end of a joint may be locked, disabled, asleep, moved away or on a
/// moving frame at once, down to a tick in which no body at all can move.
#[test]
fn locks_and_disabled_ends_in_any_order_solve_alike() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let play = |threads: usize, seed: u32| {
        crate::physics::set_threads(threads);
        let mut w = mechanisms();
        let ids = w.poses().map(|(id, _)| id.to_owned()).collect::<Vec<_>>();
        let mut state = seed;
        let mut roll = |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % n
        };
        let mut locked = crate::Locks::default();
        let mut digests = vec![];
        for tick in 1..=240 {
            let id = &ids[roll(ids.len())];
            match roll(12) {
                0..=2 => drop(locked.actors.insert(id.clone())),
                3 => locked.actors.clear(),
                4 => locked.actors.extend(ids.iter().cloned()),
                5 | 6 => {
                    let enabled = !w.pose(id).unwrap().enabled;
                    w.apply(id, BodyAction::Enabled(enabled)).unwrap();
                }
                7 if w.body(id).unwrap().kind == BodyKind::Dynamic => {
                    w.apply(id, BodyAction::Impulse([0.4, 1., -0.3])).unwrap();
                }
                8 if w.body(id).unwrap().kind == BodyKind::Dynamic => {
                    let frame = w.pose(id).unwrap().frame.is_none().then(|| "lift".to_owned());
                    w.apply(id, BodyAction::Frame(frame)).unwrap();
                }
                _ => {}
            }
            w.step_locked(&t, 0., tick, &locked, None).unwrap();
            digests.push(crate::fingerprint(&w));
        }
        digests
    };
    for seed in 1..=6 {
        let alone = play(1, seed);
        let shared = play(8, seed);
        let differs = alone.iter().zip(&shared).position(|(a, b)| a != b);
        assert_eq!(differs, None, "seed {seed}: first tick at which 1 and 8 threads differ");
    }
    crate::physics::set_threads(0);
}
