//! A tick keeps buffers, the patches of resting pairs and a padded pair list
//! in memory. None of it may show in a result: a world that is stepped with
//! warm memory must equal one that starts every tick with none.
use super::*;

/// A copy that does not know whether it is at rest, so its next tick runs.
pub(super) fn restless(w: &Physics) -> Physics {
    let mut w = w.clone();
    std::ops::DerefMut::deref_mut(&mut w.0);
    w
}

/// Step a copy on a new thread, which has no memory of earlier ticks.
fn cold(w: &Physics, t: &Terrain) -> Physics {
    let mut w = restless(w);
    std::thread::scope(|s| s.spawn(move || (w.step(t, 0.).unwrap(), w).1).join().unwrap())
}

pub(super) fn step_both(w: &mut Physics, t: &Terrain, what: &str) {
    let expected = cold(w, t);
    w.step(t, 0.).unwrap();
    assert_eq!(crate::fingerprint(w), crate::fingerprint(&expected), "{what}");
}

pub(super) fn stacks() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for k in 0..12u8 {
        let (x, y) = (f32::from(k / 3) * 1.5, 0.26 + f32::from(k % 3) * 0.51);
        put(&mut w, &format!("b{k:02}"), body(cube(0.25, 0.25, 0.25)), [x, y, 0.]);
    }
    w
}

#[test]
fn memory_of_earlier_ticks_never_shows() {
    let _turn = thread_turn();
    let mut t = Terrain::default();
    let mut w = stacks();
    let run = |w: &mut Physics, t: &Terrain, ticks: usize, what: &str| {
        for tick in 0..ticks {
            step_both(w, t, &format!("{what}, tick {tick}"));
        }
    };
    run(&mut w, &t, 90, "stacks come to rest");
    assert!(w.poses().all(|(_, p)| p.sleeping));
    // Another shape at the same pose and index, still asleep.
    let old = w.0.bodies["b01"].body.clone();
    w.0.bodies.get_mut("b01").unwrap().body =
        mesh::SharedBody::new(Body { shape: sphere(0.25), ..(*old).clone() }).unwrap();
    run(&mut w, &t, 40, "a box turns into a sphere");
    // A body whose ID sorts first moves every index by one.
    put(&mut w, "a", body(sphere(0.2)), [0., 3., 0.]);
    run(&mut w, &t, 40, "a body joins");
    w.remove("a").unwrap();
    run(&mut w, &t, 40, "a body leaves");
    // The ground rises into sleeping bodies, which keep their pairs with it.
    run(&mut w, &t, 60, "the bodies rest again");
    assert!(w.pose("b00").unwrap().sleeping);
    t.elevation += 0.05;
    run(&mut w, &t, 60, "the ground rises");
    // The ground drops away under sleeping bodies.
    t.elevation -= 0.5;
    let before = w.pose("b00").unwrap().translation[1];
    run(&mut w, &t, 60, "the ground sinks");
    assert!(w.pose("b00").unwrap().translation[1] < before - 0.3);
}

#[test]
fn worlds_that_take_turns_do_not_mix() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let (mut a, mut b) = (stacks(), stacks());
    b.0.bodies.get_mut("b01").unwrap().body = mesh::SharedBody::new(body(sphere(0.25))).unwrap();
    for tick in 0..60 {
        step_both(&mut a, &t, &format!("first world, tick {tick}"));
        step_both(&mut b, &t, &format!("second world, tick {tick}"));
    }
}

/// The pair list of a tick holds while bodies stay inside their padding. Fast
/// and spinning bodies leave it, also by a bounce in the middle of a tick.
#[test]
fn the_padded_pair_list_misses_no_contact() {
    let mut config = PhysicsConfig { substeps: 4, ..Default::default() };
    config.gravity = [0.; 3];
    let mut w = Physics::new(config).unwrap();
    let t = void();
    for k in 0..40u16 {
        let x = f32::from(k);
        let bar = Body {
            velocity: [[-60., 45., 0.][usize::from(k % 3)], 0., x * 0.3 - 6.],
            angular_velocity: [0., 25., x],
            restitution: 1.,
            ..body(cube(0.8, 0.1, 0.1))
        };
        put(&mut w, &format!("b{k:02}"), bar, [x * 0.9 - 18., 0., (x * 0.37).sin()]);
    }
    let mut touched = 0;
    for _ in 0..30 {
        let bodies = w.0.bodies.iter().map(|(id, e)| solver::Rigid::new(id, e, None, None)).collect::<Vec<_>>();
        solver::check_pairs(&w.0.config, &t, bodies);
        w.step(&t, 0.).unwrap();
        touched += w.events().len();
    }
    assert!(touched > 50, "only {touched} contacts");
}

/// Passes over many bodies run on several threads. Riders of a moving frame
/// must feel its motion there too.
#[test]
fn many_bodies_ride_a_frame_alike_on_every_thread_count() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let run = |threads| {
        crate::parallel::with_threads(threads, || {
            let mut w = Physics::new(PhysicsConfig::default()).unwrap();
            let ship = Body { kind: BodyKind::Kinematic, angular_velocity: [0., 0.4, 0.2], ..body(cube(4., 0.2, 4.)) };
            put(&mut w, "ship", ship, [0., 5., 0.]);
            for k in 0..1100u16 {
                let (x, z) = (f32::from(k % 34), f32::from(k / 34));
                let rider = Body { frame: (k % 2 == 0).then(|| "ship".into()), ..body(sphere(0.05)) };
                put(&mut w, &format!("r{k:04}"), rider, [x * 0.2 - 3.4, 5.4, z * 0.2 - 3.3]);
            }
            for _ in 0..8 {
                w.step(&t, 0.).unwrap();
            }
            crate::fingerprint(&w)
        })
    };
    let alone = run(1);
    for threads in [4, 8] {
        assert_eq!(run(threads), alone, "{threads} threads");
    }
}

/// Whatever happens to a body between two ticks, no contact of the body it was
/// may survive: a new place, another size at the old place, a lock, a load, a
/// jump back in a replay.
#[test]
fn no_edit_leaves_a_stale_contact() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let mut done = std::collections::BTreeMap::<&str, usize>::new();
    let mut reused = 0;
    let mut skipped = 0;
    for (threads, seed) in [(1, 1u32), (8, 2), (3, 3)] {
        crate::physics::set_threads(threads);
        let mut w = stacks();
        put(&mut w, "shelf", solid(cube(0.6, 0.1, 0.6)), [0., 2., 0.]);
        put(&mut w, "top", body(cube(0.2, 0.2, 0.2)), [0., 2.32, 0.]);
        let mut state = seed;
        let mut roll = |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % n
        };
        let mut locks = crate::Locks::default();
        let mut past = vec![];
        for tick in 1..=330 {
            // Edits come in pairs of ticks with rests between them, so most
            // of them meet bodies that lie still and pairs that are kept.
            let ids = w.poses().map(|(id, _)| id.to_owned()).collect::<Vec<_>>();
            let id = &ids[roll(ids.len())];
            let pose = w.pose(id).unwrap().clone();
            let what = if tick < 60 || tick % 10 > 1 { "rest" } else {
                match roll(9) {
                    0 => {
                        let [x, y, z] = pose.translation;
                        let to = [x + [0., 0.1, 1.5][roll(3)], y + [0., 0.3][roll(2)], z];
                        w.apply(id, BodyAction::Teleport { translation: to, rotation: pose.rotation }).unwrap();
                        "teleport"
                    }
                    1 => {
                        w.apply(id, BodyAction::Enabled(!pose.enabled)).unwrap();
                        "enable or disable"
                    }
                    2 if ids.len() > 8 => {
                        w.remove(id).unwrap();
                        "remove"
                    }
                    3 | 4 => {
                        // The same name and index at the same place.
                        let old = w.body(id).unwrap().clone();
                        let shape = [cube(0.3, 0.2, 0.25), cube(0.2, 0.25, 0.3), sphere(0.25)][roll(3)].clone();
                        w.remove(id).unwrap();
                        w.insert(id, &Body { shape, ..old }, pose.translation, pose.rotation).unwrap();
                        // Asleep at once, so the pair itself does not move either.
                        let entry = w.0.bodies.get_mut(id).unwrap();
                        if entry.body.kind == BodyKind::Dynamic && entry.pose.enabled && roll(2) == 0 {
                            entry.pose.sleeping = true;
                            entry.quiet = SLEEP_TICKS;
                        }
                        "resize"
                    }
                    5 => {
                        if !locks.actors.remove(id) {
                            locks.actors.insert(id.clone());
                        }
                        "lock or unlock"
                    }
                    6 => {
                        w = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
                        "load"
                    }
                    7 if !past.is_empty() => {
                        w = Physics::clone(&past[roll(past.len())]);
                        "jump back"
                    }
                    _ => {
                        put(&mut w, &format!("a{tick}"), body(sphere(0.2)), [0.1, 3.5, 0.]);
                        "insert"
                    }
                }
            };
            *done.entry(what).or_default() += 1;
            if tick % 50 == 0 {
                past.push(w.clone());
            }
            let mut cold = restless(&w);
            std::thread::scope(|s| s.spawn(|| cold.step_locked(&t, 0., tick, &locks, None).unwrap()).join().unwrap());
            skipped += usize::from(locks.actors.is_empty() && w.0.resting());
            w.step_locked(&t, 0., tick, &locks, None).unwrap();
            assert_eq!(crate::fingerprint(&w), crate::fingerprint(&cold), "{what} {id}, tick {tick}, {threads} threads");
            reused += w.poses().filter(|(_, p)| p.sleeping).count();
        }
    }
    crate::physics::set_threads(0);
    assert!(done.len() == 9 && done.values().all(|&n| n >= 5), "{done:?}");
    assert!(reused > 5000, "only {reused} bodies at rest");
    assert!(skipped > 40, "only {skipped} ticks skipped");
}

/// 300 boxes that rest on the ground, far more than `stacks` holds.
fn field() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for k in 0..300u16 {
        let at = [f32::from(k % 20) - 10., 0.21, f32::from(k / 20)];
        put(&mut w, &format!("f{k:03}"), body(cube(0.2, 0.2, 0.2)), at);
    }
    w
}

/// Run `f` on a new thread, which keeps no memory yet.
fn afresh<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    std::thread::scope(|s| s.spawn(f).join().unwrap())
}

#[test]
fn a_small_or_empty_world_gives_the_memory_of_a_large_one_back() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let run = |w: &mut Physics, ticks: u32| {
        for _ in 0..ticks {
            w.step(&t, 0.).unwrap();
        }
        solver::kept_bytes()
    };
    let alone = afresh(|| run(&mut stacks(), 200));
    afresh(|| {
        let large = run(&mut field(), 30);
        assert!(large > 5 * alone, "{large} and {alone} bytes");
        let mut w = stacks();
        assert!(run(&mut w, 100) > large / 2, "given back too soon");
        // The tick after the release has no memory, and that must not show.
        for tick in 0..40 {
            step_both(&mut w, &t, &format!("around the release, tick {tick}"));
        }
        let kept = run(&mut w, 1);
        assert!(kept <= 2 * alone, "still {kept} of {large} bytes, {alone} are enough");
    });
    afresh(|| {
        run(&mut field(), 30);
        let mut empty = Physics::new(PhysicsConfig::default()).unwrap();
        assert!(run(&mut empty, 100) > 0);
        assert_eq!(run(&mut empty, 40), 0);
    });
}

#[test]
fn worlds_of_different_size_that_take_turns_keep_the_memory() {
    let _turn = thread_turn();
    let t = Terrain::default();
    afresh(|| {
        let (mut large, mut small) = (field(), stacks());
        for _ in 0..30 {
            large.step(&t, 0.).unwrap();
        }
        let full = solver::kept_bytes();
        for tick in 0..400 {
            // The large world gets one tick in a hundred.
            if tick % 100 == 0 { &mut large } else { &mut small }.step(&t, 0.).unwrap();
            assert!(solver::kept_bytes() > full / 2, "allocated anew at tick {tick}");
        }
    });
}
