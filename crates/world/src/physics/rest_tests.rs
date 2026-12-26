//! A world at rest skips its ticks. No result may show that, and nothing that
//! changes the world may be missed.
use super::memory_tests::{restless, stacks, step_both};
use super::*;

/// Stacks, a weight on a rope, a box on a lift that stands still and a sensor
/// that a box lies in, until a tick changes nothing.
fn at_rest(t: &Terrain) -> Physics {
    let mut w = stacks();
    put(&mut w, "hook", solid(cube(0.1, 0.1, 0.1)), [8., 3., 0.]);
    put(&mut w, "weight", body(sphere(0.2)), [8., 2., 0.]);
    put(&mut w, "lift", Body { kind: BodyKind::Kinematic, ..body(cube(1., 0.1, 1.)) }, [12., 1., 0.]);
    put(&mut w, "rider", Body { frame: Some("lift".into()), ..body(cube(0.2, 0.2, 0.2)) }, [12., 1.31, 0.]);
    put(&mut w, "zone", Body { sensor: true, ..solid(cube(1., 1., 1.)) }, [0., 0.5, 0.]);
    let rope = Joint { id: Some("rope".into()), a: "weight".into(), b: "hook".into(), anchor_a: [0.; 3], anchor_b: [0.; 3], kind: JointKind::Rope { length: 1. }, contacts: false, ..Joint::default() };
    w.add_joint(rope).unwrap();
    settled(w, t)
}

fn settled(mut w: Physics, t: &Terrain) -> Physics {
    for _ in 0..400 {
        if w.0.resting() {
            return w;
        }
        w.step(t, 0.).unwrap();
    }
    panic!("never at rest");
}

#[test]
fn a_world_at_rest_stays_what_it_is() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let mut w = at_rest(&t);
    assert!(w.events().iter().any(|e| e.sensor) && w.events().len() > 12);
    let first = crate::fingerprint(&w);
    for tick in 0..100 {
        step_both(&mut w, &t, &format!("tick {tick}"));
        assert!(w.0.resting());
    }
    assert_eq!(crate::fingerprint(&w), first);
    // The rest is no part of the state.
    let other = restless(&w);
    assert!(!other.0.resting() && w == other);
    let text = serde_json::to_string(&w).unwrap();
    assert_eq!(text, serde_json::to_string(&other).unwrap());
    let mut loaded: Physics = serde_json::from_str(&text).unwrap();
    assert!(!loaded.0.resting() && w.clone().0.resting());
    for tick in 0..5 {
        step_both(&mut loaded, &t, &format!("after loading, tick {tick}"));
    }
    assert!(loaded.0.resting());

    // An unrelated piece can leave without copying any resting contacts.
    put(&mut w, "far", solid(cube(0.1, 0.1, 0.1)), [90., 2., 0.]);
    let before = w.clone();
    w.remove("far").unwrap();
    assert!(w.0.events.shares(&before.0.events));
    assert!(w.0.contact_impulses.shares(&before.0.contact_impulses));
}

#[test]
fn every_change_ends_the_rest() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let calm = at_rest(&t);
    let id = "b02";
    let pose = calm.pose(id).unwrap().clone();
    let act = |id: &'static str, action: BodyAction| {
        Box::new(move |w: &mut Physics| w.apply(id, action.clone()).unwrap()) as Box<dyn Fn(&mut Physics)>
    };
    let edits: Vec<(&str, Box<dyn Fn(&mut Physics)>)> = vec![
        ("impulse", act(id, BodyAction::Impulse([0.5, 0., 0.]))),
        ("force", act(id, BodyAction::Force([0., 0.1, 0.]))),
        ("torque", act(id, BodyAction::Torque([0., 0.1, 0.]))),
        ("velocity", act(id, BodyAction::Velocity([0., 1., 0.]))),
        ("teleport", act(id, BodyAction::Teleport { translation: [0., 5., 0.], rotation: IDENTITY })),
        ("teleport to its place", act(id, BodyAction::Teleport { translation: pose.translation, rotation: pose.rotation })),
        ("disable", act("b00", BodyAction::Enabled(false))),
        ("frame", act(id, BodyAction::Frame(Some("lift".into())))),
        ("lift", act("lift", BodyAction::Velocity([0., 0.5, 0.]))),
        ("target", act("lift", BodyAction::KinematicTarget { translation: [12., 1.1, 0.], rotation: IDENTITY })),
        ("remove", Box::new(|w| w.remove("b00").unwrap())),
        ("insert", Box::new(|w| put(w, "a", body(sphere(0.2)), [0., 4., 0.]))),
        ("gravity", Box::new(|w| w.set_gravity([0., -3., 0.]).unwrap())),
        ("rope", Box::new(|w| w.retune(0, JointKind::Rope { length: 0.5 }).unwrap())),
        ("shift", Box::new(|w| w.shift([0., 0.5, 0.]).unwrap())),
        ("contacts consumed", Box::new(|w| w.consume_paused_contacts())),
    ];
    for (what, edit) in &edits {
        let mut w = calm.clone();
        step_both(&mut w, &t, what);
        edit(&mut w);
        assert!(!w.0.resting(), "{what} went unnoticed");
        for tick in 0..25 {
            step_both(&mut w, &t, &format!("{what}, tick {tick}"));
        }
    }
    // A lock steps a changed copy, and the world goes on from its result.
    let mut w = calm.clone();
    let mut locks = crate::Locks::default();
    locks.actors.insert(id.into());
    for tick in 1..=10 {
        let mut other = restless(&w);
        w.step_locked(&t, 0., tick, &locks, None).unwrap();
        other.step_locked(&t, 0., tick, &locks, None).unwrap();
        assert_eq!(crate::fingerprint(&w), crate::fingerprint(&other), "locked, tick {tick}");
    }
}

/// The ground is no part of the state, so the rest remembers it.
#[test]
fn other_ground_ends_the_rest() {
    let _turn = thread_turn();
    let flat = Terrain::default();
    let hill = Terrain {
        brushes: vec![crate::terrain::Brush { center: [0., 0.], radius: 4., core: 0., add: 0.6, level: None }],
        ..Default::default()
    };
    let sunk = Terrain { elevation: -0.5, ..Default::default() };
    let calm = at_rest(&flat);
    for (name, t) in [("hill", &hill), ("sunk", &sunk)] {
        let mut w = calm.clone();
        for tick in 0..60 {
            step_both(&mut w, t, &format!("{name}, tick {tick}"));
        }
        assert!(w.pose("b00") != calm.pose("b00"), "{name} went unnoticed");
    }
    // Uneven ground allows a rest as well.
    let mut w = at_rest(&hill);
    step_both(&mut w, &hill, "at rest on a hill");
    assert!(w.0.resting());
    // An error of the ground is still reported.
    let bad = Terrain { wavelength: 0., ..Default::default() };
    let mut w = calm.clone();
    assert!(w.step(&bad, 0.).is_err() && w.step_at(&flat, 0., 0).is_err() && w.step(&flat, f32::NAN).is_err());
    assert_eq!(w, calm);
}

/// A single sample of a height field is enough, wherever it lies.
#[test]
fn one_changed_height_ends_the_rest() {
    let _turn = thread_turn();
    let field = |i: usize, cm: i16| {
        let mut heights = vec![0; 17 * 17];
        heights[i] = cm;
        let field = crate::terrain::HeightField { origin: [-8.; 2], spacing: 1., columns: 17, rows: 17, cm: heights };
        Terrain { field: Some(field), ..Default::default() }
    };
    let flat = field(0, 0);
    let mut calm = Physics::new(PhysicsConfig::default()).unwrap();
    put(&mut calm, "box", body(cube(0.25, 0.25, 0.25)), [0., 0.26, 0.]);
    let calm = settled(calm, &flat);
    assert!(calm.clone().0.skip(&flat.clone(), 0., None).is_some());
    for (name, t, moves) in [("under the box", field(8 * 17 + 8, 20), true), ("in a corner", field(288, 20), false)] {
        assert!(calm.clone().0.skip(&t, 0., None).is_none(), "{name} went unnoticed");
        let mut w = calm.clone();
        for tick in 0..60 {
            step_both(&mut w, &t, &format!("{name}, tick {tick}"));
        }
        assert_eq!(w.pose("box") != calm.pose("box"), moves, "{name}");
    }
}

/// Ground made by a plugin consists of static meshes. They are bodies and so
/// part of the state. A part that another one replaces, that streams out or that
/// a missing plugin never makes leaves nobody asleep in the air.
#[test]
fn ground_made_of_meshes_ends_the_rest_when_it_changes() {
    let _turn = thread_turn();
    let t = Terrain { form: crate::Landform::Void, ..Default::default() };
    let part = |y: f32| {
        let vertices = vec![[-4., y, -4.], [4., y, -4.], [4., y, 4.], [-4., y, 4.]];
        solid(Shape::Mesh { vertices, triangles: vec![[0, 2, 1], [0, 3, 2]] })
    };
    let mut calm = Physics::new(PhysicsConfig::default()).unwrap();
    for (k, x) in [("east", 4.), ("west", -4.)] {
        put(&mut calm, &format!("ground_{k}"), part(0.), [x, 0., 0.]);
        put(&mut calm, &format!("on_{k}"), body(cube(0.25, 0.25, 0.25)), [x, 0.26, 0.]);
    }
    let calm = settled(calm, &t);
    let height = |w: &Physics, id: &str| w.pose(id).unwrap().translation[1];
    let swap = |w: &mut Physics, y: f32| {
        w.remove("ground_east").unwrap();
        put(w, "ground_east", part(y), [4., 0., 0.]);
    };
    type Edit<'a> = Box<dyn Fn(&mut Physics) + 'a>;
    let edits: Vec<(&str, Edit, std::ops::Range<f32>)> = vec![
        ("removed", Box::new(|w| w.remove("ground_east").unwrap()), -99.0..-1.),
        ("streamed out", Box::new(|w| w.remove_many(&["ground_east".into()].into()).unwrap()), -99.0..-1.),
        ("disabled", Box::new(|w| w.apply("ground_east", BodyAction::Enabled(false)).unwrap()), -99.0..-1.),
        ("replaced by lower ground", Box::new(|w| swap(w, -0.5)), -0.3..-0.2),
        ("replaced by the same", Box::new(|w| swap(w, 0.)), 0.24..0.26),
        ("moved down", Box::new(|w| w.apply("ground_east", BodyAction::Teleport { translation: [4., -0.5, 0.], rotation: IDENTITY }).unwrap()), -0.3..-0.2),
    ];
    for (what, edit, lands) in &edits {
        let mut w = calm.clone();
        step_both(&mut w, &t, what);
        edit(&mut w);
        assert!(!w.0.resting(), "{what} went unnoticed");
        for tick in 0..60 {
            step_both(&mut w, &t, &format!("{what}, tick {tick}"));
        }
        assert!(lands.contains(&height(&w, "on_east")), "{what}: {}", height(&w, "on_east"));
        assert_eq!(height(&w, "on_west"), height(&calm, "on_west"), "{what}");
    }
}

/// Bodies that are awake or move keep a world going, although all others sleep.
#[test]
fn a_moving_or_sleepless_body_prevents_the_rest() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let mover = Body { kind: BodyKind::Kinematic, velocity: [0.01, 0., 0.], ..body(cube(0.2, 0.2, 0.2)) };
    let sleepless = Body { can_sleep: false, ..body(cube(0.2, 0.2, 0.2)) };
    for (id, other) in [("mover", mover), ("sleepless", sleepless)] {
        let mut w = at_rest(&t);
        put(&mut w, id, other, [-9., 0.21, 3.]);
        for tick in 0..80 {
            step_both(&mut w, &t, &format!("{id}, tick {tick}"));
            assert!(!w.0.resting(), "{id}, tick {tick}");
        }
    }
}

/// Queries keep a tree of the static bodies. Asking does not end the rest, and
/// skipped ticks do not leave an old tree behind.
#[test]
fn queries_see_the_world_at_rest_and_after_it() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let mut w = at_rest(&t);
    let down = ray([8., 9., 0.], [0., -1., 0.]);
    let seen = |w: &Physics, first: &str| {
        let hits = w.query_index().query(&t, &down).unwrap();
        assert_eq!(hits, restless(w).query(&t, &down).unwrap());
        assert_eq!(hits.first().map(|h| h.id.as_str()), Some(first));
    };
    for _ in 0..10 {
        w.step(&t, 0.).unwrap();
        seen(&w, "hook");
        assert!(w.0.resting());
    }
    let calm = w.clone();
    w.apply("hook", BodyAction::Enabled(false)).unwrap();
    seen(&w, "weight");
    put(&mut w, "roof", solid(cube(1., 0.1, 1.)), [8., 6., 0.]);
    w.step(&t, 0.).unwrap();
    seen(&w, "roof");
    seen(&calm, "hook");
}

/// A sea that rises with the clock.
struct Tide;
impl crate::plugin::services::WaterField for Tide {
    fn sample(&self, _: glam::Vec3, seconds: f32) -> Option<crate::plugin::services::WaterSurfaceSample> {
        Some(crate::plugin::services::WaterSurfaceSample {
            height: seconds - 3.,
            normal: glam::Vec3::Y,
            density: 1.,
            drag: 2.5,
            kind: 1,
            ..Default::default()
        })
    }
}

/// Water changes by the clock and can lift a body that sleeps, so a world with
/// a body that floats takes full ticks while there is a water field.
#[test]
fn rising_water_lifts_a_body_at_rest() {
    let _turn = thread_turn();
    let t = Terrain::default();
    let tick_both = |w: &mut Physics, tick: u32| {
        let mut other = restless(w);
        w.step_at_with_water(&t, 0., tick, Some(&Tide)).unwrap();
        other.step_at_with_water(&t, 0., tick, Some(&Tide)).unwrap();
        assert_eq!(serde_json::to_string(&*w).unwrap(), serde_json::to_string(&other).unwrap(), "tick {tick}");
    };
    let mut w = at_rest(&t);
    put(&mut w, "crate", Body { buoyancy: 2., ..body(cube(0.2, 0.2, 0.2)) }, [-9., 0.2, 3.]);
    let mut dry = at_rest(&t);
    for _ in 0..60 {
        w.step(&t, 0.).unwrap();
        dry.step(&t, 0.).unwrap();
    }
    assert!(w.0.resting() && dry.0.resting());
    for tick in 1..=400 {
        tick_both(&mut w, tick);
        tick_both(&mut dry, tick);
        // Bodies that do not float skip their ticks even so.
        assert!(dry.0.resting());
    }
    assert!(w.pose("crate").unwrap().translation[1] > 1.);
    // A flat world has no water, and its clock stays empty.
    let mut flat = Physics::new(PhysicsConfig { plane: Some(Plane::Xz), ..Default::default() }).unwrap();
    put(&mut flat, "puck", body(sphere(0.2)), [0., 0., 0.]);
    for tick in 1..=80 {
        tick_both(&mut flat, tick);
    }
    assert!(flat.0.resting());
}
