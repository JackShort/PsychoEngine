//! Bodies that sleep in water notice when its level changes.
use super::memory_tests::restless;
use super::*;
use crate::plugin::services::{WaterField, WaterSurfaceSample};

struct Sea(f32);
impl WaterField for Sea {
    fn sample(&self, _: glam::Vec3, _: f32) -> Option<WaterSurfaceSample> {
        Some(WaterSurfaceSample { height: self.0, normal: glam::Vec3::Y, density: 1., drag: 2.5, kind: 1, ..Default::default() })
    }
}

/// A sea three metres deep at level 0. A light and a heavy crate lie on the
/// bottom. Two buoys are tied to it, one with a short rope and one with a long.
fn harbor() -> (Physics, Terrain) {
    let t = Terrain { water: crate::Water::Sea, elevation: -3., ..Default::default() };
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    let floats = |shape, buoyancy| Body { buoyancy, ..body(shape) };
    put(&mut w, "light", floats(cube(0.25, 0.25, 0.25), 2.), [0., -2.74, 0.]);
    put(&mut w, "heavy", floats(cube(0.25, 0.25, 0.25), 0.5), [2., -2.74, 0.]);
    for (id, x, length) in [("short", 5., 1.), ("long", 8., 4.)] {
        let anchor = format!("{id}_anchor");
        put(&mut w, &anchor, solid(cube(0.1, 0.1, 0.1)), [x, -2.9, 0.]);
        put(&mut w, id, floats(sphere(0.25), 2.), [x, -2.7, 0.]);
        let rope = Joint { id: Some(id.into()), a: id.into(), b: anchor, anchor_a: [0.; 3], anchor_b: [0.; 3], kind: JointKind::Rope { length }, contacts: false, ..Joint::default() };
        w.add_joint(rope).unwrap();
    }
    (w, t)
}

/// Step until nothing changes or for `ticks`, and compare every tick with one
/// that cannot be skipped.
fn run(w: &mut Physics, t: &Terrain, level: f32, field: bool, ticks: u32) {
    let sea = Sea(level);
    for _ in 0..ticks {
        let tick = w.0.water_tick.unwrap_or(0) + 1;
        let mut other = restless(w);
        for w in [&mut *w, &mut other] {
            w.step_at_with_water(t, level, tick, field.then_some(&sea as &dyn WaterField)).unwrap();
        }
        assert_eq!(crate::fingerprint(&*w), crate::fingerprint(&other), "level {level}, tick {tick}");
    }
}
fn height(w: &Physics, id: &str) -> f32 {
    w.pose(id).unwrap().translation[1]
}
fn asleep(w: &Physics, id: &str) -> bool {
    w.pose(id).unwrap().sleeping
}

#[test]
fn sleepers_follow_the_water_up_and_down() {
    let _turn = thread_turn();
    for field in [false, true] {
        let (mut w, t) = harbor();
        run(&mut w, &t, -10., field, 200);
        assert!(["light", "heavy", "short", "long"].iter().all(|id| asleep(&w, id)));
        let bottom = height(&w, "heavy");
        run(&mut w, &t, 0., field, 900);
        for (id, y) in [("light", 0.), ("short", -1.9), ("long", 0.), ("heavy", bottom)] {
            near(height(&w, id), y, 0.01);
        }
        assert!(["long", "short", "heavy"].iter().all(|id| asleep(&w, id)));
        // The taut rope of the short buoy goes on holding it.
        for _ in 0..50 {
            run(&mut w, &t, 0., field, 1);
            assert!(asleep(&w, "short"), "field {field}");
        }
        run(&mut w, &t, -1.5, field, 900);
        for (id, y) in [("light", -1.5), ("short", -1.9), ("long", -1.5), ("heavy", bottom)] {
            near(height(&w, id), y, 0.01);
        }
        run(&mut w, &t, -10., field, 900);
        for id in ["light", "short", "long", "heavy"] {
            near(height(&w, id), bottom, 0.01);
            assert!(asleep(&w, id), "{id}");
        }
    }
}

/// A level that rises by a fifth of a millimetre a tick is noticed as well,
/// since a sleeping body remembers its lift and not the last level.
#[test]
fn a_slow_tide_is_noticed() {
    let _turn = thread_turn();
    let (mut w, t) = harbor();
    run(&mut w, &t, -2.8, false, 200);
    assert!(asleep(&w, "light"));
    let bottom = height(&w, "light");
    for k in 0..3000u16 {
        run(&mut w, &t, -2.8 + 0.0002 * f32::from(k), false, 1);
    }
    assert!(height(&w, "light") > bottom + 0.2, "{}", height(&w, "light"));
}

/// Nothing wakes without a change, and a small one costs no full ticks for long.
#[test]
fn still_water_wakes_nobody() {
    let _turn = thread_turn();
    let (mut w, t) = harbor();
    // Without the light crate, which floats freely and so never sleeps.
    w.remove("light").unwrap();
    run(&mut w, &t, 0., false, 900);
    assert!(w.0.resting());
    let before = w.clone();
    run(&mut w, &t, 0., false, 50);
    assert_eq!(before, w);
    let long = height(&w, "long");
    run(&mut w, &t, 0.0001, false, 1);
    assert!(asleep(&w, "long") && height(&w, "long") == long);
    run(&mut w, &t, 0.0001, false, 2);
    assert!(w.0.resting());
    run(&mut w, &t, 0.3, false, 1);
    assert!(!asleep(&w, "long"));

    // What a sleeper remembers survives a save, and one from an older save,
    // which has no such note, starts from the water that it finds.
    let text = serde_json::to_string(&before).unwrap();
    let mut loaded: Physics = serde_json::from_str(&text).unwrap();
    assert_eq!(loaded, before);
    run(&mut loaded, &t, 0.3, false, 1);
    assert!(!asleep(&loaded, "long"));
    let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut notes = 0;
    for body in old["bodies"].as_object_mut().unwrap().values_mut() {
        notes += usize::from(body.as_object_mut().unwrap().remove("lift").is_some());
    }
    assert_eq!(notes, 3);
    let mut old: Physics = serde_json::from_value(old).unwrap();
    run(&mut old, &t, 0., false, 1);
    assert_eq!(old.poses().collect::<Vec<_>>(), before.poses().collect::<Vec<_>>());
    run(&mut old, &t, -10., false, 900);
    near(height(&old, "long"), -2.75, 0.01);
}

/// Waves under a body that lies on the bottom don't keep it awake.
#[test]
fn waves_leave_a_heavy_sleeper_alone() {
    let _turn = thread_turn();
    let (mut w, t) = harbor();
    run(&mut w, &t, -2.7, true, 200);
    assert!(asleep(&w, "heavy"));
    for k in 0..200u16 {
        let level = -2.7 + 0.2 * (f32::from(k) * 0.1).sin();
        run(&mut w, &t, level, true, 1);
        assert!(asleep(&w, "heavy"), "wave {k}");
    }
}

/// A plugin may report water of any density, so the lift that a sleeper
/// remembers can be far above its `buoyancy`. Its save must still load.
#[test]
fn a_sleeper_in_very_dense_water_can_be_saved() {
    struct Dense;
    impl WaterField for Dense {
        fn sample(&self, at: glam::Vec3, time: f32) -> Option<WaterSurfaceSample> {
            Sea(0.).sample(at, time).map(|s| WaterSurfaceSample { density: 60., ..s })
        }
    }
    let _turn = thread_turn();
    let (mut w, t) = harbor();
    let mut saved = 0;
    for tick in 1..=900 {
        w.step_at_with_water(&t, 0., tick, Some(&Dense)).unwrap();
        if w.0.bodies["short"].lift.is_some_and(|l| l > 100.) {
            let text = serde_json::to_string(&w).unwrap();
            assert_eq!(serde_json::from_str::<Physics>(&text).unwrap(), w);
            saved += 1;
        }
    }
    assert!(saved > 0);
}
