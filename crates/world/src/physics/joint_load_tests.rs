//! Heavy loads on light bodies that hang on joints. Whatever is left when the
//! passes over joints end must not add energy.
use super::*;
use crate::parallel::with_threads;

const WHEELS: [(f32, f32, f32); 12] = [
    (2.145, 0.12, 1.),
    (2.145, 0.2, 1.),
    (4., 0.2, 1.),
    (6., 0.2, 1.),
    (6., 0.4, 1.),
    (2.145, 0.2, 4.),
    (10., 0.2, 1.),
    (10., 0.4, 1.),
    (20., 0.2, 1.),
    (20., 0.4, 1.),
    (35., 0.2, 1.),
    (35., 0.4, 1.),
];

/// A post holds a light body on a slider along X, and that one a wheel of
/// 35 kg on a hinge about X, `far` out. All of it is turned by `turn`.
fn wheel((mass, far, inertia): (f32, f32, f32), turn: Q, limits: Option<[f32; 2]>, second: bool) -> Physics {
    let slider = JointKind::Slider {
        axis_b: [1., 0., 0.],
        rotation: IDENTITY,
        limits,
        motor_speed: 0.,
        max_force: 0.,
        spring: None,
    };
    let hinge = JointKind::Hinge {
        axis_a: [1., 0., 0.],
        axis_b: [1., 0., 0.],
        motor_speed: 0.,
        max_torque: 0.,
        limits: None,
        spring: None,
    };
    let mut joints = vec![
        Joint { a: "light".into(), b: "post".into(), kind: slider.clone(), ..Joint::default() },
        Joint { a: "wheel".into(), b: "light".into(), anchor_b: [far, 0., 0.], kind: hinge.clone(), ..Joint::default() },
    ];
    if second {
        // Another way from the post to the wheel closes a loop.
        joints.push(Joint { a: "other".into(), b: "post".into(), kind: slider.clone(), ..Joint::default() });
        joints.push(Joint { a: "wheel".into(), b: "other".into(), anchor_b: [far, 0., 0.], kind: hinge.clone(), ..Joint::default() });
    }
    let mut w = Physics::new(PhysicsConfig { joints, ..Default::default() }).unwrap();
    let k = mass / 2.145 * inertia;
    let light = Body {
        mass,
        inertia: Some([0.0206 * k, 0.0104 * k, 0.0104 * k]),
        can_sleep: false,
        group: 1,
        ..body(sphere(0.05))
    };
    let heavy = Body {
        mass: 35.11,
        inertia: Some([0.2528, 0.1557, 0.1557]),
        can_sleep: false,
        group: 1,
        ..body(sphere(0.12))
    };
    let rotation = turn.to_array().map(|x| x as f32);
    let out = arr(turn * V::new(f64::from(far), 0., 0.)).map(|x| x as f32);
    w.insert("post", &solid(sphere(0.02)), [0.; 3], rotation).unwrap();
    w.insert("light", &light, [0.; 3], rotation).unwrap();
    if second {
        w.insert("other", &light, [0.; 3], rotation).unwrap();
    }
    w.insert("wheel", &heavy, out, rotation).unwrap();
    w
}

/// Links of 1 kg that hang straight from a pin, the last of `load` kg.
fn chain(links: usize, load: f32) -> Physics {
    let name = |i: usize| format!("link{i:03}");
    let joint = |i: usize| Joint {
        a: name(i),
        b: if i == 0 { "pin".into() } else { name(i - 1) },
        anchor_a: [0., 0.15, 0.],
        anchor_b: if i == 0 { [0.; 3] } else { [0., -0.15, 0.] },
        ..Joint::default()
    };
    let joints = (0..links).map(joint).collect();
    let mut w = Physics::new(PhysicsConfig { joints, ..Default::default() }).unwrap();
    w.insert("pin", &solid(sphere(0.05)), [0.; 3], IDENTITY).unwrap();
    for i in 0..links {
        let mass = if i + 1 == links { load } else { 1. };
        let link = Body { mass, can_sleep: false, ..body(capsule(0.04, 0.11)) };
        w.insert(&name(i), &link, [0., -0.15 - 0.3 * i as f32, 0.], IDENTITY).unwrap();
    }
    w
}

/// `count` chains of six links that fall across each other onto a floor.
fn heap(count: usize) -> Physics {
    let name = |i: usize, k: usize| format!("chain{i:02}{k}");
    let link = |i: usize, k: usize| Joint {
        a: name(i, k),
        b: name(i, k - 1),
        anchor_a: [-0.15, 0., 0.],
        anchor_b: [0.15, 0., 0.],
        ..Joint::default()
    };
    let joints = (0..count).flat_map(|i| (1..6).map(move |k| link(i, k))).collect();
    let mut w = Physics::new(PhysicsConfig { joints, ..Default::default() }).unwrap();
    w.insert("floor", &solid(cube(5., 0.5, 5.)), [0., -0.5, 0.], IDENTITY).unwrap();
    for i in 0..count {
        let turn = Q::from_rotation_y(i as f64 * 1.1);
        for k in 0..6 {
            let at = turn * V::new(0.3 * k as f64 - 0.75, 0.2 + 0.12 * i as f64, 0.);
            let rotation = turn.to_array().map(|x| x as f32);
            w.insert(&name(i, k), &body(cube(0.12, 0.05, 0.05)), arr(at).map(|x| x as f32), rotation).unwrap();
        }
    }
    w
}

/// The fastest that a body moves and turns within `ticks`.
fn fastest(w: &mut Physics, ticks: u32) -> [f32; 2] {
    let length = |v: [f32; 3]| v.iter().map(|v| v * v).sum::<f32>().sqrt();
    let mut most = [0f32; 2];
    for tick in 1..=ticks {
        if w.step_at(&void(), 0., tick).is_err() {
            return [f32::INFINITY; 2];
        }
        for (_, pose) in w.poses() {
            most = [most[0].max(length(pose.velocity)), most[1].max(length(pose.angular_velocity))];
        }
    }
    most
}

fn slanted() -> Q {
    Q::from_rotation_y(0.7) * Q::from_rotation_z(0.5)
}

fn push(w: &mut Physics, id: &str, impulse: [f32; 3]) {
    w.apply(id, BodyAction::Impulse(impulse)).unwrap();
}

/// The post reaches into the nearest wheel and pushes it away at 0.27 m/s.
fn at_rest([speed, turn]: [f32; 2], case: (f32, f32, f32)) {
    let nearest = case.1 < 0.15;
    assert!(speed < if nearest { 0.3 } else { 0.002 } && turn < 0.07, "{case:?}: {speed} m/s, {turn} rad/s");
}

#[test]
fn a_heavy_wheel_out_on_a_light_body_stays_at_rest() {
    for case in WHEELS {
        at_rest(fastest(&mut wheel(case, Q::IDENTITY, None, false), 600), case);
        // Turned about its axis and to another one, the axis stays level.
        let turn = Q::from_rotation_y(0.7) * Q::from_rotation_x(0.4);
        at_rest(fastest(&mut wheel(case, turn, None, false), 600), case);
    }
}

#[test]
fn a_heavy_wheel_on_a_slanted_axis_rests_on_its_stop() {
    for case in WHEELS {
        let mut w = wheel(case, slanted(), Some([-0.05, 0.]), false);
        // It slides 5 cm down to the stop first.
        assert!(fastest(&mut w, 120)[0] < 0.7);
        let [speed, turn] = fastest(&mut w, 480);
        assert!(speed < 0.002 && turn < 0.002, "{case:?}: {speed} m/s, {turn} rad/s");
    }
}

#[test]
fn a_pushed_heavy_wheel_does_not_gain_speed() {
    for case in WHEELS {
        let mut w = wheel(case, Q::IDENTITY, None, false);
        push(&mut w, "wheel", [0., 20., 10.]);
        let first = fastest(&mut w, 1)[1];
        let [speed, turn] = fastest(&mut w, 599);
        assert!(speed < 0.3 && turn < first + 0.07, "{case:?}: {speed} m/s, {turn} rad/s after {first}");
    }
}

#[test]
fn a_heavy_wheel_on_the_ground_or_on_two_sliders_stays_at_rest() {
    for case in WHEELS {
        let mut w = wheel(case, Q::IDENTITY, None, false);
        w.insert("ground", &solid(cube(5., 0.5, 5.)), [0., -0.62, 0.], IDENTITY).unwrap();
        at_rest(fastest(&mut w, 600), case);
        at_rest(fastest(&mut wheel(case, Q::IDENTITY, None, true), 600), case);
    }
}

#[test]
fn a_straight_chain_holds_a_heavy_load_at_rest() {
    // The longest takes the way of large groups.
    for (links, load) in [(9, 20.), (17, 5.), (17, 20.), (17, 1000.), (60, 200.), (100, 50.)] {
        let [speed, turn] = fastest(&mut chain(links, load), 600);
        assert!(speed < 0.01 && turn < 0.001, "{links} links, {load} kg: {speed} m/s, {turn} rad/s");
    }
}

#[test]
fn a_straight_chain_beside_a_wall_stays_at_rest() {
    for (links, load) in [(9, 20.), (17, 100.), (70, 20.)] {
        let mut w = chain(links, load);
        w.insert("wall", &solid(cube(0.1, 1., 1.)), [0.1401, -1., 0.], IDENTITY).unwrap();
        let [speed, turn] = fastest(&mut w, 600);
        assert!(speed < 0.01 && turn < 0.001, "{links} links, {load} kg: {speed} m/s, {turn} rad/s");
    }
}

#[test]
fn a_pushed_chain_with_a_heavy_load_does_not_gain_speed() {
    for (links, load) in [(9, 20.), (17, 5.), (17, 20.), (17, 100.), (60, 200.)] {
        let mut w = chain(links, load);
        push(&mut w, "link000", [0.5, 0., 0.]);
        fastest(&mut w, 300);
        let [early, _] = fastest(&mut w, 300);
        let [late, _] = fastest(&mut w, 600);
        assert!(early < 0.5 && late < 1.1 * early + 0.01, "{links} links, {load} kg: {early} m/s, then {late}");
    }
}

#[test]
fn two_strands_hold_one_load_at_rest() {
    let strand = |s: usize, i: usize| format!("strand{s}link{i:02}");
    for (links, load) in [(8, 100.), (16, 20.), (28, 50.)] {
        let mut joints = vec![];
        for s in 0..2 {
            let x = s as f32 - 0.5;
            for i in 0..links {
                let (b, anchor_b) = if i == 0 {
                    ("pin".into(), [x, 0., 0.])
                } else {
                    (strand(s, i - 1), [0., -0.15, 0.])
                };
                joints.push(Joint { a: strand(s, i), b, anchor_a: [0., 0.15, 0.], anchor_b, ..Joint::default() });
            }
            joints.push(Joint {
                a: "load".into(),
                b: strand(s, links - 1),
                anchor_a: [x, 0.1, 0.],
                anchor_b: [0., -0.15, 0.],
                ..Joint::default()
            });
        }
        let mut w = Physics::new(PhysicsConfig { joints, ..Default::default() }).unwrap();
        w.insert("pin", &solid(sphere(0.05)), [0.; 3], IDENTITY).unwrap();
        let part = |mass, shape| Body { mass, can_sleep: false, group: 1, ..body(shape) };
        for s in 0..2 {
            for i in 0..links {
                let at = [s as f32 - 0.5, -0.15 - 0.3 * i as f32, 0.];
                w.insert(&strand(s, i), &part(1., capsule(0.04, 0.11)), at, IDENTITY).unwrap();
            }
        }
        let at = [0., -0.3 * links as f32 - 0.1, 0.];
        w.insert("load", &part(load, cube(0.6, 0.1, 0.1)), at, IDENTITY).unwrap();
        let [speed, turn] = fastest(&mut w, 600);
        assert!(speed < 0.01 && turn < 0.01, "{links} links, {load} kg: {speed} m/s, {turn} rad/s");
    }
}

#[test]
fn joints_know_the_weight_that_a_long_chain_puts_on_them() {
    // Below joint 4 hang 12 links of 1 kg and 20 kg, with the link it holds.
    let weight = 32. * 9.81;
    let broken = |force: f32| {
        let mut w = chain(17, 20.);
        fastest(&mut w, 60);
        w.set_joint_break(4, Some(force), None).unwrap();
        let mut broken = vec![];
        for tick in 1..=300 {
            w.step_at(&void(), 0., tick).unwrap();
            broken.extend(w.broken_joints().iter().map(|b| (tick, b.index, b.force)));
        }
        (w, broken)
    };
    assert!(broken(1.02 * weight).1.is_empty());
    let (mut w, broken) = broken(0.98 * weight);
    let [(tick, 4, force)] = broken[..] else { panic!("{broken:?}") };
    assert!((force - weight).abs() < 0.01 * weight, "{force} in tick {tick}");
    // Both parts are planned anew: one hangs on, the other falls in one piece.
    let speed = |w: &Physics, id: &str| w.pose(id).unwrap().velocity[1];
    assert!(speed(&w, "link003").abs() < 0.001);
    assert!(speed(&w, "link004") < -40. && (speed(&w, "link004") - speed(&w, "link016")).abs() < 0.001);
    assert!(fastest(&mut w, 1)[1] < 0.01);
}

/// Seven links that reach out from a post, each on a hinge with stops, and a
/// load on the last. `turn` drives the first hinge about the post's axis.
fn boom(load: f32, turn: Option<f32>) -> Physics {
    let name = |i: usize| format!("part{i}");
    let joint = |i: usize| {
        let (axis, motor_speed, max_torque, limits) = match turn {
            Some(speed) if i == 0 => ([0., 1., 0.], speed, 1.0e5, None),
            _ => ([0., 0., 1.], 0., 0., Some([-0.05, 0.05])),
        };
        Joint {
            a: name(i),
            b: if i == 0 { "post".into() } else { name(i - 1) },
            anchor_a: [-0.15, 0., 0.],
            anchor_b: if i == 0 { [0.; 3] } else { [0.15, 0., 0.] },
            kind: JointKind::Hinge { axis_a: axis, axis_b: axis, motor_speed, max_torque, limits, spring: None },
            ..Joint::default()
        }
    };
    let joints = (0..7).map(joint).collect();
    let mut w = Physics::new(PhysicsConfig { joints, ..Default::default() }).unwrap();
    w.insert("post", &solid(sphere(0.02)), [0.; 3], IDENTITY).unwrap();
    for i in 0..7 {
        let mass = if i == 6 { load } else { 1. };
        let part = Body { mass, can_sleep: false, group: 1, ..body(cube(0.12, 0.05, 0.05)) };
        w.insert(&name(i), &part, [0.15 + 0.3 * i as f32, 0., 0.], IDENTITY).unwrap();
    }
    w
}

#[test]
fn a_loaded_boom_rests_on_its_stops() {
    for load in [1., 5., 20.] {
        let mut w = boom(load, None);
        fastest(&mut w, 300);
        let [speed, turn] = fastest(&mut w, 600);
        assert!(speed < 0.01 && turn < 0.01, "{load} kg: {speed} m/s, {turn} rad/s");
    }
}

#[test]
fn a_motor_turns_a_loaded_boom_at_its_speed() {
    for load in [1., 5., 20.] {
        let mut w = boom(load, Some(1.));
        fastest(&mut w, 300);
        let [_, most] = fastest(&mut w, 600);
        let turn = w.pose("part6").unwrap().angular_velocity[1];
        assert!((turn - 1.).abs() < 0.02 && most < 1.05, "{load} kg: {turn} rad/s, at most {most}");
    }
}

/// Balls of 1 kg in a square, joined to their neighbours. The top row hangs
/// from a pin and one ball at the bottom weighs `load` kg.
fn net(n: usize, load: f32, ropes: bool) -> Physics {
    let name = |i: usize, j: usize| format!("knot{i:02}{j:02}");
    let mut joints = vec![];
    let mut tie = |a: String, b: String, anchor_a: [f32; 3], anchor_b: [f32; 3]| {
        let kind = if ropes { JointKind::Rope { length: 0.2 } } else { JointKind::Ball };
        let short = |x: [f32; 3]| if ropes { x.map(|x| x / 3.) } else { x };
        let pinned = b == "pin";
        joints.push(Joint { a, b, anchor_a: if pinned && ropes { [0., 0.1, 0.] } else { short(anchor_a) }, anchor_b: if pinned { anchor_b } else { short(anchor_b) }, kind, ..Joint::default() });
    };
    for i in 0..n {
        for j in 0..n {
            if i == 0 { tie(name(i, j), "pin".into(), [0., 0.3, 0.], [0.3 * j as f32, 0., 0.]); }
            if i > 0 { tie(name(i, j), name(i - 1, j), [0., 0.15, 0.], [0., -0.15, 0.]); }
            if j > 0 { tie(name(i, j), name(i, j - 1), [-0.15, 0., 0.], [0.15, 0., 0.]); }
        }
    }
    let mut w = Physics::new(PhysicsConfig { joints, ..Default::default() }).unwrap();
    w.insert("pin", &solid(sphere(0.05)), [0.; 3], IDENTITY).unwrap();
    for i in 0..n {
        for j in 0..n {
            let mass = if i + 1 == n && j == n / 2 { load } else { 1. };
            let knot = Body { mass, can_sleep: false, group: 1, ..body(sphere(0.05)) };
            w.insert(&name(i, j), &knot, [0.3 * j as f32, -0.3 - 0.3 * i as f32, 0.], IDENTITY).unwrap();
        }
    }
    w
}

/// Planks of 5 kg between two posts, each on two hinges to the next, with a body
/// of `load` kg lying on it. They start in balance: from one to the next the
/// slope changes by `bend`. The hinges have `limits`.
fn bridge(planks: usize, load: f32, bend: f64, limits: Option<[f32; 2]>) -> Physics {
    bridge_in(planks, load, bend, limits, PhysicsConfig::default().substeps)
}

fn bridge_in(planks: usize, load: f32, bend: f64, limits: Option<[f32; 2]>, substeps: u8) -> Physics {
    let name = |i: usize| format!("plank{i:02}");
    let (wide, gap) = (0.3f64, 0.02f64);
    let end = |i: usize| {
        (0..i).map(|k| V::new(1., bend * (k as f64 - (planks as f64 - 1.) / 2.), 0.).normalize() * (wide + gap)).sum::<V>()
    };
    let mut joints = vec![];
    for i in 0..=planks {
        for z in [-0.5f32, 0.5] {
            let side = |s: f32| [s * (wide + gap) as f32 / 2., 0., z];
            let far = end(i);
            let post = [far.x as f32, far.y as f32, z];
            let (a, b, anchor_a, anchor_b) = if i == 0 {
                (name(0), "posts".to_owned(), side(-1.), post)
            } else if i == planks {
                (name(i - 1), "posts".to_owned(), side(1.), post)
            } else {
                (name(i), name(i - 1), side(-1.), side(1.))
            };
            let kind = JointKind::Hinge { axis_a: [0., 0., 1.], axis_b: [0., 0., 1.], motor_speed: 0., max_torque: 0., limits, spring: None };
            joints.push(Joint { a, b, anchor_a, anchor_b, kind, ..Joint::default() });
        }
    }
    let mut w = Physics::new(PhysicsConfig { joints, substeps, ..Default::default() }).unwrap();
    w.insert("posts", &solid(sphere(0.02)), [0.; 3], IDENTITY).unwrap();
    for i in 0..planks {
        let (a, b) = (end(i), end(i + 1));
        let turn = Q::from_rotation_z((b.y - a.y).atan2(b.x - a.x));
        let plank = Body { mass: 5., can_sleep: false, group: 1, friction: 0.8, ..body(cube(wide as f32 / 2., 0.03, 0.6)) };
        w.insert(&name(i), &plank, arr((a + b) / 2.).map(|x| x as f32), turn.to_array().map(|x| x as f32)).unwrap();
    }
    if load > 0. {
        let at = [end(planks).x as f32 / 2., end(planks / 2).y as f32 + 0.2, 0.];
        w.insert("walker", &Body { mass: load, can_sleep: false, friction: 0.8, ..body(cube(0.15, 0.15, 0.3)) }, at, IDENTITY).unwrap();
    }
    w
}

#[test]
fn a_net_with_a_heavy_load_stays_at_rest() {
    // The last has enough joints for a large group in a debug build.
    for (n, load) in [(4, 1.), (4, 20.), (5, 100.), (7, 20.)] {
        let [speed, turn] = fastest(&mut net(n, load, false), 200);
        assert!(speed < 0.01 && turn < 0.05, "{n} by {n} with {load} kg: {speed} m/s, {turn} rad/s");
        // Ropes stretch a little at first.
        let mut ropes = net(n, load, true);
        fastest(&mut ropes, 100);
        let [speed, turn] = fastest(&mut ropes, 100);
        assert!(speed < 0.01 && turn < 0.2, "{n} by {n} of ropes with {load} kg: {speed} m/s, {turn} rad/s");
    }
}

/// A straight bridge can only carry a load with a very hard pull, which turns the
/// light planks fast. Shorter substeps follow a harder pull.
#[test]
fn a_long_straight_bridge_comes_to_rest_under_a_load() {
    for (load, substeps) in [(80., 4), (200., 8)] {
        let mut w = bridge_in(24, load, 0., None, substeps);
        fastest(&mut w, 300);
        let [speed, turn] = fastest(&mut w, 100);
        assert!(speed < 0.5 && turn < 1., "{load} kg, {substeps} substeps: {speed} m/s, {turn} rad/s");
        let lowest = w.poses().map(|(_, pose)| pose.translation[1]).fold(0f32, f32::min);
        assert!(lowest > -0.3, "{load} kg, {substeps} substeps: {lowest} m");
    }
}

#[test]
fn a_rope_bridge_hangs_at_rest_and_carries_a_load() {
    // The bends keep it in balance, and with none it is straight between its
    // ends, so that no force on them could hold a load without any give.
    for (planks, bend) in [(8, 0.05), (24, 0.03)] {
        let [speed, turn] = fastest(&mut bridge(planks, 0., bend, None), 200);
        assert!(speed < 0.05 && turn < 0.2, "{planks} planks: {speed} m/s, {turn} rad/s");
    }
    for (planks, bend, limits) in [(12, 0.05, None), (12, 0., None), (8, 0., Some([-0.01, 0.01]))] {
        let mut w = bridge(planks, 80., bend, limits);
        let [speed, _] = fastest(&mut w, 200);
        assert!(speed < 3., "{planks} planks, bend {bend}: {speed} m/s");
        let [speed, turn] = fastest(&mut w, 100);
        assert!(speed < 0.4 && turn < 1., "{planks} planks, bend {bend}, later: {speed} m/s, {turn} rad/s");
        let lowest = w.poses().map(|(_, pose)| pose.translation[1]).fold(0f32, f32::min);
        assert!(lowest > -1.5, "{planks} planks, bend {bend}: {lowest} m");
    }
}

#[test]
fn a_heap_of_chains_comes_to_rest() {
    // The first is a small group, the second a large one in a debug build.
    for count in [3, 12] {
        let mut w = heap(count);
        fastest(&mut w, 300);
        let [speed, turn] = fastest(&mut w, 60);
        assert!(speed < 0.2 && turn < 1., "{count} chains: {speed} m/s, {turn} rad/s");
        for (id, pose) in w.poses().filter(|(id, _)| *id != "floor") {
            let at = pose.translation;
            assert!((0.03..0.8).contains(&at[1]) && at[0].hypot(at[2]) < 3., "{count} chains: {id} at {at:?}");
        }
    }
}

#[test]
fn joints_are_the_same_on_every_number_of_threads_and_after_a_restore() {
    // Two groups below the size for large ones, and one above that touches a wall.
    // Then groups with loops, the last above that size, and heaps of groups.
    let mut start = vec![chain(17, 20.), boom(5., Some(1.)), chain(70, 20.)];
    start.extend([bridge(8, 80., 0., Some([-0.1, 0.1])), net(4, 20., true), net(8, 20., false), net(8, 20., true)]);
    start.extend([heap(3), heap(12)]);
    start[2].insert("wall", &solid(cube(0.1, 1., 1.)), [0.1401, -1., 0.], IDENTITY).unwrap();
    push(&mut start[0], "link000", [0.5, 0., 0.]);
    push(&mut start[2], "link010", [0.5, 0., 0.]);
    for w in &mut start[4..7] {
        push(w, "knot0202", [0.5, 0., 2.]);
    }
    let run = |threads: usize, restore: bool| {
        with_threads(threads, || {
            let mut out = vec![];
            for (i, w) in start.iter().enumerate() {
                let mut w = w.clone();
                for tick in 1..=if i < 3 { 150 } else { 50 } {
                    if restore && tick % 40 == 0 {
                        w = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
                    }
                    w.step_at(&void(), 0., tick).unwrap();
                }
                out.push(serde_json::to_vec(&w).unwrap());
            }
            out
        })
    };
    let one = run(1, false);
    for threads in [1, 2, 3, 8] {
        assert!(run(threads, true) == one, "{threads} threads");
    }
}
