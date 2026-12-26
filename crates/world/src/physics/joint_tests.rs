//! Limits, springs, sliders and cones at the default 4 substeps and 4
//! iterations, including sleep, warm starts and checkpoint continuation.
use super::*;
use crate::physics::joints::Frames;
use std::f32::consts::PI;

fn link(a: &str, b: &str, anchor_a: [f32; 3], anchor_b: [f32; 3], kind: JointKind) -> Joint {
    Joint {
        id: None,
        a: a.into(),
        b: b.into(),
        anchor_a,
        anchor_b,
        kind,
        contacts: false,
        ..Joint::default()
    }
}
fn world(gravity: [f32; 3], joints: Vec<Joint>) -> Physics {
    Physics::new(PhysicsConfig {
        gravity,
        joints,
        ..Default::default()
    })
    .unwrap()
}
fn hinge(axis: [f32; 3], limits: Option<[f32; 2]>, spring: Option<Spring>) -> JointKind {
    JointKind::Hinge {
        axis_a: axis,
        axis_b: axis,
        motor_speed: 0.,
        max_torque: 0.,
        limits,
        spring,
    }
}
fn frames(w: &Physics, index: usize) -> Frames {
    let joint = &w.config().joints[index];
    let (JointKind::Hinge { axis_a, axis_b, .. } | JointKind::ConeTwist { axis_a, axis_b, .. }) =
        joint.kind
    else {
        panic!("joint {index} has no axes")
    };
    let q = |id: &str| quat(w.pose(id).unwrap().rotation);
    Frames::new(q(&joint.a), q(&joint.b), axis_a, axis_b)
}
/// World separation of a joint's two anchors.
fn gap(w: &Physics, index: usize) -> f64 {
    let joint = &w.config().joints[index];
    let at = |id: &str, anchor: [f32; 3]| {
        let p = w.pose(id).unwrap();
        vec(p.translation) + quat(p.rotation) * vec(anchor)
    };
    (at(&joint.a, joint.anchor_a) - at(&joint.b, joint.anchor_b)).length()
}
fn bar() -> Body {
    body(cube(0.5, 0.05, 0.05))
}

#[test]
fn hinge_limits_stop_a_driven_and_a_swinging_bar() {
    // Free of gravity, a spun bar stops dead on its upper limit.
    let joint = link("bar", "pin", [-0.5, 0., 0.], [0.; 3], hinge([0., 1., 0.], Some([-0.5, 1.]), None));
    let mut w = world([0.; 3], vec![joint]);
    put(&mut w, "bar", bar(), [0.5, 0., 0.]);
    put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
    w.apply("bar", BodyAction::AngularImpulse([0., 0.4, 0.])).unwrap();
    let mut most = f64::MIN;
    for _ in 0..240 {
        run(&mut w, &void(), 1);
        most = most.max(frames(&w, 0).hinge());
        assert!(gap(&w, 0) < 0.0005);
    }
    assert!(most < 1.001, "overshoot to {most}");
    near(frames(&w, 0).hinge() as f32, 1., 0.001);
    near(w.pose("bar").unwrap().angular_velocity[1], 0., 0.001);

    // Under gravity a pendulum released from 1.2 rad is caught at ±0.4.
    let joint = link("bar", "pin", [0., 0.5, 0.], [0.; 3], hinge([0., 0., 1.], Some([-0.4, 0.4]), None));
    let mut w = world([0., -9.81, 0.], vec![joint]);
    let tilt = Q::from_rotation_z(0.4);
    w.insert("bar", &body(cube(0.05, 0.5, 0.05)), arr(tilt * dvec3(0., -0.5, 0.)), tilt.to_array().map(|x| x as f32))
        .unwrap();
    put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
    near(frames(&w, 0).hinge() as f32, 0.4, 0.0001);
    w.apply("bar", BodyAction::AngularImpulse([0., 0., 0.3])).unwrap();
    let (mut low, mut high) = (f64::MAX, f64::MIN);
    for _ in 0..600 {
        run(&mut w, &void(), 1);
        let angle = frames(&w, 0).hinge();
        low = low.min(angle);
        high = high.max(angle);
    }
    assert!(low > -0.402 && high < 0.402, "left the range: {low}..{high}");
    assert!(low < -0.39, "the swing never reached the lower stop: {low}");
}

#[test]
fn a_loaded_stop_holds_then_sleeps_and_wakes_with_its_group() {
    // A horizontal lever rests on its lower limit. Two more links hang below.
    let joints = vec![
        link("lever", "pin", [-0.5, 0., 0.], [0.; 3], hinge([0., 0., 1.], Some([0., 1.]), None)),
        link("upper", "lever", [0., 0.25, 0.], [0.5, 0., 0.], JointKind::Ball),
        link("lower", "upper", [0., 0.25, 0.], [0., -0.25, 0.], JointKind::Ball),
    ];
    let mut w = world([0., -9.81, 0.], joints);
    put(&mut w, "lever", bar(), [0.5, 0., 0.]);
    put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
    for (id, y) in [("upper", -0.25), ("lower", -0.75)] {
        let weight = Body {
            mass: 5.,
            ..body(capsule(0.05, 0.2))
        };
        put(&mut w, id, weight, [1., y, 0.]);
    }
    let mut asleep = 0;
    for tick in 0..400 {
        run(&mut w, &void(), 1);
        let angle = frames(&w, 0).hinge();
        assert!(angle.abs() < 0.002, "the stop gave way to {angle} at tick {tick}");
        for i in 0..3 {
            assert!(gap(&w, i) < 0.0005, "joint {i} opened {} at tick {tick}", gap(&w, i));
        }
        let all = ["lever", "upper", "lower"].iter().all(|id| w.pose(id).unwrap().sleeping);
        asleep = if all { asleep + 1 } else { 0 };
    }
    // Held by joints alone, the group sleeps and is not woken by rounding.
    assert!(asleep >= 200, "asleep for only {asleep} consecutive ticks");
    let saved = serde_json::to_value(&w).unwrap();
    let impulses = saved["jointImpulses"].as_array().unwrap();
    assert_eq!(impulses.len(), 3);
    // The pin carries the whole 11 kg over one half-kick of 1/240 s.
    near(impulses[0][1].as_f64().unwrap() as f32, 11. * 9.81 / 240., 0.02);
    let restored: Physics = serde_json::from_value(saved).unwrap();
    assert_eq!(restored, w);

    w.apply("lower", BodyAction::Impulse([4., 0., 0.])).unwrap();
    run(&mut w, &void(), 2);
    for id in ["lever", "upper", "lower"] {
        assert!(!w.pose(id).unwrap().sleeping, "{id} stayed asleep");
    }
    for _ in 0..240 {
        run(&mut w, &void(), 1);
        assert!(frames(&w, 0).hinge() > -0.002);
    }
}

#[test]
fn a_sleeping_body_follows_a_snapped_kinematic_partner() {
    let joint = link("bob", "hand", [0., 0.3, 0.], [0.; 3], JointKind::Ball);
    let mut w = world([0., -9.81, 0.], vec![joint]);
    put(&mut w, "bob", body(sphere(0.1)), [0., -0.3, 0.]);
    let hand = Body {
        kind: BodyKind::Kinematic,
        ..body(sphere(0.05))
    };
    put(&mut w, "hand", hand, [0.; 3]);
    run(&mut w, &void(), 80);
    assert!(w.pose("bob").unwrap().sleeping);
    w.apply("hand", BodyAction::Teleport { translation: [0.2, 0., 0.], rotation: IDENTITY })
        .unwrap();
    run(&mut w, &void(), 120);
    assert!(gap(&w, 0) < 0.0005, "left behind by {}", gap(&w, 0));
}

fn soft(stiffness: f32, damping: f32) -> Option<Spring> {
    Some(Spring {
        stiffness,
        damping,
        ..Default::default()
    })
}

#[test]
fn springs_settle_at_their_static_deflection_and_stay_bounded_when_stiff() {
    // 2 kg on a 400 N/m spring of rest length 1 m stretches by m g / k.
    let hang = |stiffness, damping| {
        let kind = JointKind::Distance {
            distance: 1.,
            spring: soft(stiffness, damping),
        };
        let mut w = world([0., -9.81, 0.], vec![link("bob", "pin", [0.; 3], [0.; 3], kind)]);
        let bob = Body {
            mass: 2.,
            ..body(sphere(0.1))
        };
        put(&mut w, "bob", bob, [0., -1., 0.]);
        put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
        w
    };
    let mut w = hang(400., 30.);
    run(&mut w, &void(), 600);
    near(w.pose("bob").unwrap().translation[1], -1. - 2. * 9.81 / 400., 0.0005);

    // Far above the explicit stability limit the motion still contracts.
    let mut stiff = hang(5.0e7, 0.);
    stiff.apply("bob", BodyAction::Impulse([0., -3., 0.])).unwrap();
    for _ in 0..600 {
        run(&mut stiff, &void(), 1);
        let p = stiff.pose("bob").unwrap();
        assert!((p.translation[1] + 1.).abs() < 0.03, "stretched to {}", p.translation[1]);
        assert!(p.velocity[1].abs() < 3.1);
    }

    // A torsion spring turns a bar to its rest angle. A torque cap limits
    // how hard it can push against a stop.
    let turn = |max_force| {
        let spring = Some(Spring {
            stiffness: 20.,
            damping: 2.,
            rest: 0.8,
            max_force,
        });
        let joint = link("bar", "pin", [-0.5, 0., 0.], [0.; 3], hinge([0., 1., 0.], None, spring));
        let mut w = world([0.; 3], vec![joint]);
        put(&mut w, "bar", bar(), [0.5, 0., 0.]);
        put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
        w
    };
    let mut w = turn(0.);
    run(&mut w, &void(), 600);
    near(frames(&w, 0).hinge() as f32, 0.8, 0.001);
    // Capped at 0.5 N·m against 16 N·m of demand: constant acceleration.
    let mut capped = turn(0.5);
    run(&mut capped, &void(), 30);
    let inertia = capped.body("bar").unwrap().principal_inertia()[1] + 0.25;
    near(capped.pose("bar").unwrap().angular_velocity[1], 0.5 * 0.5 / inertia, 0.002);
}

fn slider(limits: Option<[f32; 2]>, motor_speed: f32, max_force: f32, spring: Option<Spring>) -> JointKind {
    JointKind::Slider {
        axis_b: [0., 1., 0.],
        rotation: IDENTITY,
        limits,
        motor_speed,
        max_force,
        spring,
    }
}
fn lift(kind: JointKind) -> Physics {
    let mut w = world([0., -9.81, 0.], vec![link("car", "rail", [0.; 3], [0.; 3], kind)]);
    let car = Body {
        mass: 10.,
        ..body(cube(0.3, 0.1, 0.3))
    };
    put(&mut w, "car", car, [0.; 3]);
    put(&mut w, "rail", solid(sphere(0.05)), [0.; 3]);
    w
}
fn off_axis(w: &Physics) -> f32 {
    let p = w.pose("car").unwrap();
    let turned = rotation_delta(Q::IDENTITY, quat(p.rotation)).length() as f32;
    p.translation[0].abs().max(p.translation[2].abs()).max(turned)
}
use super::motion::rotation_delta;

#[test]
fn slider_keeps_its_axis_limits_motor_and_spring() {
    // Falls to the lower stop while knocked sideways and twisted.
    let mut w = lift(slider(Some([-1.5, 0.5]), 0., 0., None));
    w.apply("car", BodyAction::ImpulseAt { impulse: [30., 0., 12.], point: [0.3, 0.1, 0.2] })
        .unwrap();
    for _ in 0..300 {
        run(&mut w, &void(), 1);
        assert!(off_axis(&w) < 0.0005, "left the rail by {}", off_axis(&w));
        assert!(w.pose("car").unwrap().translation[1] > -1.501);
    }
    near(w.pose("car").unwrap().translation[1], -1.5, 0.0005);
    assert!(w.pose("car").unwrap().sleeping, "resting on a stop should sleep");

    // A motor stronger than the weight raises the car at its set speed,
    // then holds it against the upper stop.
    let mut w = lift(slider(Some([-1.5, 0.5]), 0.75, 150., None));
    run(&mut w, &void(), 30);
    near(w.pose("car").unwrap().velocity[1], 0.75, 0.001);
    run(&mut w, &void(), 90);
    near(w.pose("car").unwrap().translation[1], 0.5, 0.0005);
    // A motor weaker than the weight cannot hold it.
    let mut w = lift(slider(Some([-1.5, 0.5]), 0.75, 50., None));
    run(&mut w, &void(), 20);
    near(w.pose("car").unwrap().velocity[1], -(9.81 - 5.) / 3., 0.001);

    // A suspension spring carries the weight at m g / k below its rest.
    let spring = Some(Spring {
        stiffness: 2000.,
        damping: 150.,
        rest: 0.2,
        max_force: 0.,
    });
    let mut w = lift(slider(None, 0., 0., spring));
    run(&mut w, &void(), 600);
    near(w.pose("car").unwrap().translation[1], 0.2 - 10. * 9.81 / 2000., 0.0005);
    assert!(off_axis(&w) < 0.0005);
}

fn cone(swing: f32, twist: Option<[f32; 2]>, spring: Option<Spring>, target: Option<[f32; 4]>) -> JointKind {
    JointKind::ConeTwist {
        axis_a: [0., 1., 0.],
        axis_b: [0., 1., 0.],
        swing,
        twist,
        spring,
        target,
    }
}
fn limb(kind: JointKind, gravity: [f32; 3]) -> Physics {
    let mut w = world(gravity, vec![link("limb", "socket", [0., 0.4, 0.], [0.; 3], kind)]);
    put(&mut w, "limb", body(capsule(0.08, 0.32)), [0., -0.4, 0.]);
    put(&mut w, "socket", solid(sphere(0.05)), [0.; 3]);
    w
}

#[test]
fn cone_twist_bounds_swing_in_every_direction_and_twist_separately() {
    for k in 0..8 {
        let heading = f64::from(k) * std::f64::consts::FRAC_PI_4 + 0.3;
        let mut w = limb(cone(0.6, Some([-0.4, 0.9]), None, None), [0., -9.81, 0.]);
        let push = [3. * heading.cos() as f32, 0., 3. * heading.sin() as f32];
        w.apply("limb", BodyAction::ImpulseAt { impulse: push, point: [0., -0.8, 0.] }).unwrap();
        // Twist hard toward one stop or the other.
        let spin = if k % 2 == 0 { 0.05 } else { -0.05 };
        w.apply("limb", BodyAction::AngularImpulse([0., spin, 0.])).unwrap();
        let (mut widest, mut low, mut high) = (0f64, f64::MAX, f64::MIN);
        for _ in 0..360 {
            run(&mut w, &void(), 1);
            let c = frames(&w, 0).cone();
            widest = widest.max(c.swing);
            low = low.min(c.twist);
            high = high.max(c.twist);
            assert!(gap(&w, 0) < 0.0005);
        }
        assert!(widest < 0.603, "heading {k}: swing reached {widest}");
        assert!(widest > 0.59, "heading {k}: the push never reached the cone: {widest}");
        assert!(low > -0.403 && high < 0.903, "heading {k}: twist {low}..{high}");
        assert!(if k % 2 == 0 { high > 0.89 } else { low < -0.39 }, "heading {k}: twist {low}..{high}");
    }
}

#[test]
fn cone_spring_drives_a_limb_to_its_target_pose() {
    let target = Q::from_rotation_x(0.5) * Q::from_rotation_y(-0.3);
    let spring = Some(Spring {
        stiffness: 60.,
        damping: 6.,
        ..Default::default()
    });
    let mut w = limb(
        cone(1.2, Some([-1., 1.]), spring, Some(target.to_array().map(|x| x as f32))),
        [0.; 3],
    );
    run(&mut w, &void(), 600);
    // The target gives the socket in the limb's frame.
    let reached = quat(w.pose("limb").unwrap().rotation);
    let error = rotation_delta(reached * target, Q::IDENTITY).length();
    assert!(error < 0.002, "{error} rad from the target");
    assert!(gap(&w, 0) < 0.0005);
    // With no target the same spring restores the aligned rest pose.
    let mut w = limb(cone(1.2, None, spring, None), [0.; 3]);
    w.apply("limb", BodyAction::AngularImpulse([0.05, 0.02, -0.04])).unwrap();
    run(&mut w, &void(), 900);
    let c = frames(&w, 0).cone();
    assert!(c.swing < 0.002 && c.twist.abs() < 0.002, "{} {}", c.swing, c.twist);
}

/// Sixteen links that carry a weight twenty times a link's mass.
fn heavy_chain(iterations: u8) -> Physics {
    let mut joints = vec![];
    for i in 0..17 {
        let a = format!("l{i:02}");
        let b = if i == 0 { "pin".to_owned() } else { format!("l{:02}", i - 1) };
        let below = if i == 0 { [0.; 3] } else { [0., -0.15, 0.] };
        joints.push(link(&a, &b, [0., 0.15, 0.], below, JointKind::Ball));
    }
    let mut w = Physics::new(PhysicsConfig {
        joints,
        iterations,
        ..Default::default()
    })
    .unwrap();
    put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
    for i in 0..17 {
        let link = Body {
            mass: if i == 16 { 20. } else { 1. },
            velocity: [1., 0., 0.],
            ..body(capsule(0.04, 0.11))
        };
        put(&mut w, &format!("l{i:02}"), link, [0., -0.15 - 0.3 * i as f32, 0.]);
    }
    w
}

#[test]
fn a_long_heavy_chain_keeps_its_joints_closed() {
    let mut w = heavy_chain(PhysicsConfig::default().iterations);
    // The first solve starts with no remembered load. Once the chain has
    // found it, every joint stays within half a millimetre.
    for tick in 0..600 {
        run(&mut w, &void(), 1);
        let widest = (0..17).map(|i| gap(&w, i)).fold(0., f64::max);
        let bound = if tick < 30 { 0.0015 } else { 0.0005 };
        assert!(widest < bound, "a joint opened by {widest} m at tick {tick}");
    }
}

#[test]
fn a_heavy_chain_needs_only_one_iteration() {
    let mut w = heavy_chain(1);
    for _ in 0..120 {
        run(&mut w, &void(), 1);
        let widest = (0..17).map(|i| gap(&w, i)).fold(0., f64::max);
        assert!(widest < 0.0001, "{widest}");
    }
}

#[test]
fn more_iterations_keep_a_net_at_rest() {
    // Joints in a net close many loops, so its passes have to settle.
    let name = |i: usize, j: usize| format!("knot{i}{j}");
    let mut joints = vec![];
    for i in 0..4 {
        for j in 0..4 {
            let x = 0.3 * j as f32;
            if i == 0 {
                joints.push(link(&name(i, j), "pin", [0., 0.3, 0.], [x, 0., 0.], JointKind::Ball));
            } else {
                joints.push(link(&name(i, j), &name(i - 1, j), [0., 0.15, 0.], [0., -0.15, 0.], JointKind::Ball));
            }
            if j > 0 {
                joints.push(link(&name(i, j), &name(i, j - 1), [-0.15, 0., 0.], [0.15, 0., 0.], JointKind::Ball));
            }
        }
    }
    let mut w = Physics::new(PhysicsConfig { joints, iterations: 32, ..Default::default() }).unwrap();
    put(&mut w, "pin", solid(sphere(0.05)), [0.; 3]);
    for i in 0..4 {
        for j in 0..4 {
            let knot = Body { group: 1, can_sleep: false, ..body(sphere(0.05)) };
            put(&mut w, &name(i, j), knot, [0.3 * j as f32, -0.3 - 0.3 * i as f32, 0.]);
        }
    }
    for _ in 0..600 {
        run(&mut w, &void(), 1);
        for (id, pose) in w.poses() {
            assert!(vec(pose.velocity).length() < 0.01, "{id}: {:?}", pose.velocity);
        }
    }
}

/// A mechanism using every joint kind, built in either insertion order.
fn mechanism(reverse: bool) -> Physics {
    let spring = Some(Spring {
        stiffness: 300.,
        damping: 8.,
        rest: 0.1,
        max_force: 400.,
    });
    let joints = vec![
        link("arm", "base", [-0.5, 0., 0.], [0., 1., 0.], JointKind::Hinge {
            axis_a: [0., 0., 1.],
            axis_b: [0., 0., 1.],
            motor_speed: 1.5,
            max_torque: 40.,
            limits: Some([-0.6, 0.9]),
            spring: None,
        }),
        link("hand", "arm", [0., 0.2, 0.], [0.5, 0., 0.], cone(0.7, Some([-0.5, 0.5]), soft(4., 0.4), None)),
        link("car", "base", [0.; 3], [1.5, 0.5, 0.], slider(Some([-0.4, 0.6]), 0., 0., spring)),
        link("bob", "car", [0.; 3], [0., -0.1, 0.], JointKind::Distance { distance: 0.5, spring: soft(900., 5.) }),
        link("tail", "hand", [0., 0.15, 0.], [0., -0.2, 0.], JointKind::Rope { length: 0.1 }),
        link("door", "base", [-0.3, 0., 0.], [-1., 0.6, 0.], hinge([0., 1., 0.], Some([-1.2, 0.]), soft(15., 1.))),
        link("plate", "door", [0.; 3], [0.3, 0., 0.2], JointKind::Fixed { rotation: IDENTITY }),
    ];
    let mut w = world([0., -9.81, 0.], joints);
    let mut parts = vec![
        ("base", solid(cube(2., 0.1, 1.)), [0., 0.1, 0.]),
        ("arm", bar(), [0.5, 1.1, 0.]),
        ("hand", body(capsule(0.06, 0.14)), [1., 0.9, 0.]),
        ("car", body(cube(0.2, 0.1, 0.2)), [1.5, 0.6, 0.]),
        ("bob", body(sphere(0.12)), [1.5, 0.3, 0.5]),
        ("tail", body(capsule(0.04, 0.11)), [1., 0.45, 0.]),
        ("door", body(cube(0.3, 0.3, 0.03)), [-0.7, 0.7, 0.]),
        ("plate", body(cube(0.1, 0.1, 0.1)), [-0.4, 0.7, 0.2]),
        ("crate", body(cube(0.15, 0.15, 0.15)), [0.9, 2.5, 0.05]),
    ];
    if reverse {
        parts.reverse();
    }
    for (id, part, at) in parts {
        put(&mut w, id, part, at);
    }
    w
}

#[test]
fn every_joint_kind_replays_and_restores_identically() {
    let mut w = mechanism(false);
    let mut restored = mechanism(true);
    let terrain = Terrain::default();
    for tick in 1..=900u32 {
        if tick % 97 == 13 {
            let bits = crate::mix(0x5eed ^ tick);
            let id = ["hand", "bob", "door", "crate", "tail"][(bits % 5) as usize];
            let impulse = [(bits >> 8 & 255) as f32 / 128. - 1., 0.5, (bits >> 16 & 255) as f32 / 128. - 1.];
            for world in [&mut w, &mut restored] {
                world.apply(id, BodyAction::Impulse(impulse)).unwrap();
            }
        }
        run(&mut w, &terrain, 1);
        run(&mut restored, &terrain, 1);
        if tick % 37 == 0 {
            let json = serde_json::to_vec(&restored).unwrap();
            restored = serde_json::from_slice(&json).unwrap();
            assert_eq!(json, serde_json::to_vec(&w).unwrap());
        }
        assert_eq!(w, restored, "first disagreement at {tick}");
    }
    // The run exercised its limits without anything leaving its range.
    let arm = frames(&w, 0).hinge();
    assert!((-0.602..=0.902).contains(&arm), "arm at {arm}");
    let door = frames(&w, 5).hinge();
    assert!((-1.202..=0.002).contains(&door), "door at {door}");
    assert!(serde_json::to_string(&w).unwrap().contains("jointImpulses"));
}

/// The mechanism beside a heap of crates, enough contact work for several
/// worker threads. The swinging door reaches the heap, so contacts found on
/// workers feed the joints.
#[test]
fn every_joint_kind_ignores_the_contact_thread_count() {
    let _turn = thread_turn();
    let terrain = Terrain::default();
    let run_with = |threads: usize| {
        crate::physics::set_threads(threads);
        let mut w = mechanism(false);
        for i in 0..48 {
            let (column, level) = (i / 3, (i % 3) as f32);
            let at = [-1.6 + (column % 8) as f32 * 0.26, 0.32 + level * 0.25, -0.75 + (column / 8) as f32 * 0.3];
            put(&mut w, &format!("heap{i:02}"), body(cube(0.12, 0.12, 0.12)), at);
        }
        let mut digests = vec![];
        for tick in 1..=300u32 {
            if tick % 41 == 7 {
                let bits = crate::mix(0x7ead ^ tick);
                let id = ["door", "car", "hand", "heap40", "crate"][(bits % 5) as usize];
                let impulse = [(bits >> 8 & 255) as f32 / 64. - 2., 0.5, (bits >> 16 & 255) as f32 / 64. - 2.];
                w.apply(id, BodyAction::Impulse(impulse)).unwrap();
            }
            run(&mut w, &terrain, 1);
            if tick % 50 == 0 {
                digests.push(crate::fingerprint(&w));
            }
        }
        digests
    };
    let splits = || crate::physics::solver::SPLITS.with(|n| n.get());
    let single = run_with(1);
    assert_eq!(splits(), 0);
    for threads in [2, 3, 8] {
        let before = splits();
        assert_eq!(run_with(threads), single, "{threads} threads diverged");
        assert!(splits() - before > 50, "{threads} threads split only {} passes", splits() - before);
    }
    crate::physics::set_threads(0);
}

#[test]
fn joint_validation_and_serialized_compatibility() {
    let reject = |kind: JointKind| {
        assert!(link("a", "b", [0.; 3], [0.; 3], kind.clone()).validate().is_err(), "accepted {kind:?}");
    };
    reject(hinge([0., 1., 0.], Some([0.5, -0.5]), None));
    reject(hinge([0., 1., 0.], Some([-7., 0.]), None));
    reject(hinge([0., 1., 0.], Some([-4., 4.]), None));
    reject(hinge([0., 1., 0.], None, soft(0., 0.)));
    reject(hinge([0., 1., 0.], None, soft(f32::NAN, 1.)));
    reject(cone(0., None, None, None));
    reject(cone(1., Some([0., 7.]), None, None));
    reject(cone(1., None, None, Some([0., 0., 0., 2.])));
    reject(slider(Some([1., 0.]), 0., 0., None));
    reject(slider(None, 0., -1., None));
    let resting = Some(Spring {
        stiffness: 1.,
        rest: 0.1,
        ..Default::default()
    });
    reject(JointKind::Distance { distance: 1., spring: resting });
    reject(cone(1., None, resting, None));
    for kind in [
        hinge([0., 1., 0.], Some([-PI, PI]), resting),
        cone(PI, Some([0., 0.]), soft(0., 1.), None),
        slider(Some([-2., 2.]), 3., 10., resting),
    ] {
        link("a", "b", [0.; 3], [0.; 3], kind).validate().unwrap();
    }

    // Joints saved before limits and springs existed read back unchanged,
    // and a joint that uses neither still writes the same fields.
    let old = r#"{"type":"hinge","axisA":[0.0,1.0,0.0],"axisB":[0.0,1.0,0.0],"motorSpeed":2.0,"maxTorque":5.0}"#;
    let kind: JointKind = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&kind).unwrap(), old);
    let old = r#"{"type":"distance","distance":1.5}"#;
    let kind: JointKind = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&kind).unwrap(), old);
    let short: JointKind = serde_json::from_str(r#"{"type":"slider","axisB":[1,0,0],"limits":[0,2]}"#).unwrap();
    assert_eq!(serde_json::to_string(&short).unwrap(), r#"{"type":"slider","axisB":[1.0,0.0,0.0],"limits":[0.0,2.0]}"#);

    // A planar world takes a slider on its plane but no cone.
    let planar = |kind| {
        Physics::new(PhysicsConfig {
            plane: Some(Plane::Xy),
            joints: vec![link("a", "b", [0.; 3], [0.; 3], kind)],
            ..Default::default()
        })
    };
    assert!(planar(cone(1., None, None, None)).is_err());
    assert!(planar(slider(None, 0., 0., None)).is_ok());
    assert!(planar(JointKind::Slider {
        axis_b: [0., 0., 1.],
        rotation: IDENTITY,
        limits: None,
        motor_speed: 0.,
        max_force: 0.,
        spring: None,
    })
    .is_err());
}

#[test]
fn planar_slider_and_limited_hinge_stay_on_the_plane() {
    let joints = vec![
        link("car", "rail", [0.; 3], [0.; 3], JointKind::Slider {
            axis_b: [1., 0., 0.],
            rotation: IDENTITY,
            limits: Some([-1., 1.]),
            motor_speed: 0.,
            max_force: 0.,
            spring: None,
        }),
        link("flap", "car", [0., 0.3, 0.], [0., -0.1, 0.], hinge([0., 0., 1.], Some([-0.5, 0.5]), None)),
    ];
    let mut w = Physics::new(PhysicsConfig {
        plane: Some(Plane::Xy),
        joints,
        ..Default::default()
    })
    .unwrap();
    put(&mut w, "rail", solid(cube(0.05, 0.05, 0.05)), [0., 2., 0.]);
    put(&mut w, "car", body(cube(0.2, 0.1, 0.1)), [0., 2., 0.]);
    put(&mut w, "flap", body(cube(0.05, 0.3, 0.05)), [0., 1.6, 0.]);
    w.apply("car", BodyAction::Impulse([3., 0., 0.])).unwrap();
    w.apply("flap", BodyAction::Impulse([2., 0., 0.])).unwrap();
    // The flap swings below the car, which rolls freely between its stops.
    let mut reach = 0f32;
    for _ in 0..360 {
        run(&mut w, &void(), 1);
        let car = w.pose("car").unwrap();
        assert!((car.translation[1] - 2.).abs() < 0.0005 && car.translation[0].abs() < 1.0005);
        assert_eq!(car.translation[2], 0.);
        reach = reach.max(car.translation[0]);
        let flap = frames(&w, 1).hinge();
        assert!(flap.abs() < 0.502, "flap at {flap}");
        assert!(gap(&w, 1) < 0.0005);
    }
    assert!(reach > 0.999, "the car never reached its stop: {reach}");
}

#[test]
fn named_joints_are_added_read_and_tuned_while_running() {
    let mut door = link("door", "frame", [-0.5, 0., 0.], [0.; 3], hinge([0., 1., 0.], Some([0., 1.5]), None));
    door.id = Some("door.hinge".into());
    let mut w = world([0.; 3], vec![door.clone()]);
    put(&mut w, "door", bar(), [0.5, 0., 0.]);
    put(&mut w, "frame", solid(sphere(0.05)), [0.; 3]);
    put(&mut w, "bell", body(sphere(0.1)), [1., -0.5, 0.]);
    assert_eq!(w.joint_index("door.hinge"), Some(0));
    // A second joint with the same name, or with a missing body, is refused
    // and changes nothing.
    assert!(w.add_joint(door.clone()).is_err());
    assert!(w.add_joint(link("ghost", "door", [0.; 3], [0.; 3], JointKind::Ball)).is_err());
    assert_eq!(w.config().joints.len(), 1);

    // A script turns on the motor, then the door swings to its upper stop.
    w.tune("door.hinge", &serde_json::json!({ "motorSpeed": 2., "maxTorque": 5. })).unwrap();
    run(&mut w, &void(), 120);
    let reading = w.joint_reading(0).unwrap();
    near(reading.angle.unwrap(), 1.5, 0.002);
    assert!(reading.separation < 0.0005 && reading.travel.is_none() && reading.swing.is_none());
    // Narrowing the range pulls it back; a null removes a field.
    w.tune("door.hinge", &serde_json::json!({ "limits": [0., 0.5], "maxTorque": 0. })).unwrap();
    run(&mut w, &void(), 120);
    near(w.named_joints()["door.hinge"].angle.unwrap(), 0.5, 0.002);
    w.tune("door.hinge", &serde_json::json!({ "limits": null })).unwrap();
    assert!(matches!(w.config().joints[0].kind, JointKind::Hinge { limits: None, .. }));
    // An invalid change leaves the joint as it was.
    let before = w.config().joints[0].clone();
    assert!(w.tune("door.hinge", &serde_json::json!({ "limits": [1., 0.] })).is_err());
    assert!(w.tune("door.hinge", &serde_json::json!({ "length": 2. })).is_err());
    assert!(w.tune("nobody", &serde_json::json!({})).is_err());
    assert_eq!(w.config().joints[0], before);

    // A joint made mid-run holds from the next tick and survives a restore.
    let mut cord = link("bell", "door", [0., 0.1, 0.], [0.5, 0., 0.], JointKind::Rope { length: 0.6 });
    cord.id = Some("cord".into());
    assert_eq!(w.add_joint(cord).unwrap(), 1);
    w.apply("bell", BodyAction::Impulse([0., -3., 0.])).unwrap();
    let mut copy: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    run(&mut w, &void(), 90);
    run(&mut copy, &void(), 90);
    assert_eq!(w, copy);
    assert!(w.named_joints()["cord"].separation < 0.6005);
    assert!(vec(w.pose("bell").unwrap().velocity).length() < 2.);
}

#[test]
fn bodies_of_one_group_pass_through_each_other() {
    let mut w = world([0., -9.81, 0.], vec![]);
    let floor = Body { kind: BodyKind::Static, ..body(cube(2., 0.1, 2.)) };
    put(&mut w, "floor", floor, [0., -0.1, 0.]);
    for (id, group, x) in [("a", 3, 0.), ("b", 3, 0.), ("c", 4, 2.), ("d", 0, 2.)] {
        let ball = Body { group, ..body(sphere(0.2)) };
        put(&mut w, id, ball, [x, if id < "b" || id == "c" { 0.2 } else { 0.7 }, 0.]);
    }
    run(&mut w, &void(), 120);
    // b fell through a and shares its spot on the floor. d rests on c.
    near(w.pose("b").unwrap().translation[1], 0.2, 0.002);
    near(w.pose("a").unwrap().translation[1], 0.2, 0.002);
    assert!(w.pose("d").unwrap().translation[1] > 0.55);
    assert!(Physics::new(PhysicsConfig::default()).unwrap().insert("x", &Body { group: 1, ..body(sphere(0.2)) }, [0.; 3], IDENTITY).is_ok());
    // The field is absent from bodies that do not use it.
    assert!(!serde_json::to_string(&body(sphere(0.2))).unwrap().contains("group"));
}

#[test]
fn more_than_4096_joints_validate_add_step_and_roundtrip() {
    let initial = 4_200usize;
    let joints = (0..initial)
        .map(|i| link(&format!("b{i}"), "anchor", [0.; 3], [0.; 3], JointKind::Rope { length: 500. }))
        .collect::<Vec<_>>();
    let mut w = Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        substeps: 1,
        iterations: 1,
        joints,
        ..Default::default()
    })
    .unwrap();
    put(&mut w, "anchor", solid(sphere(0.2)), [-5., 0., -5.]);
    for i in 0..=initial {
        let x = (i % 65) as f32 * 2.;
        let z = (i / 65) as f32 * 2.;
        put(&mut w, &format!("b{i}"), body(sphere(0.2)), [x, 0., z]);
    }
    let added = w
        .add_joint(link(&format!("b{initial}"), "anchor", [0.; 3], [0.; 3], JointKind::Rope { length: 500. }))
        .unwrap();
    assert_eq!(added, initial);
    assert_eq!(w.config().joints.len(), initial + 1);
    w.step(&void(), 0.).unwrap();
    let wire = serde_json::to_vec(&w).unwrap();
    let restored: Physics = serde_json::from_slice(&wire).unwrap();
    assert_eq!(restored.config().joints.len(), initial + 1);
    assert_eq!(restored, w);
}

#[test]
fn runtime_joint_lifecycle_enable_anchors_and_remove() {
    let mut w = world([0., -9.81, 0.], vec![]);
    put(&mut w, "pin", solid(sphere(0.05)), [0., 3., 0.]);
    put(&mut w, "bob", body(sphere(0.15)), [0., 2., 0.]);

    // Dynamically create a named ball joint via gameplay edit API.
    w.apply_joint_edit(
        "tether",
        &serde_json::json!({
            "a": "bob",
            "b": "pin",
            "anchorA": [0., 1., 0.],
            "anchorB": [0., 0., 0.],
            "kind": { "type": "ball" }
        }),
    )
    .unwrap();
    assert_eq!(w.joint_index("tether"), Some(0));
    run(&mut w, &void(), 30);
    near(w.pose("bob").unwrap().translation[1], 2.0, 0.02);

    // Shift anchorA closer so the bob rises toward the pin.
    w.apply_joint_edit("tether", &serde_json::json!({ "anchorA": [0., 0.5, 0.] }))
        .unwrap();
    run(&mut w, &void(), 45);
    near(w.pose("bob").unwrap().translation[1], 2.5, 0.03);

    // Suspend the joint without removing it — bob falls freely under gravity.
    w.apply_joint_edit("tether", &serde_json::json!({ "enabled": false }))
        .unwrap();
    assert!(!w.named_joints()["tether"].enabled);
    let y_before = w.pose("bob").unwrap().translation[1];
    let mut copy: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    run(&mut w, &void(), 25);
    run(&mut copy, &void(), 25);
    assert_eq!(w, copy);
    assert!(w.pose("bob").unwrap().translation[1] < y_before - 0.5);

    // Remove the joint via null.
    w.apply_joint_edit("tether", &serde_json::Value::Null).unwrap();
    assert_eq!(w.joint_index("tether"), None);
    assert!(w.config().joints.is_empty());
}

#[test]
fn breakable_joint_breaks_under_force_and_replays_deterministically() {
    let mut hinge_joint = link("weight", "hook", [0., 0.5, 0.], [0.; 3], JointKind::Ball);
    hinge_joint.id = Some("cord".into());
    hinge_joint.break_force = Some(25.0);
    let mut w = world([0., -9.81, 0.], vec![hinge_joint]);
    put(&mut w, "hook", solid(sphere(0.05)), [0., 4., 0.]);
    // 5 kg mass exerts ~49 N > 25 N break_force.
    put(
        &mut w,
        "weight",
        Body {
            mass: 5.0,
            ..body(sphere(0.15))
        },
        [0., 3.5, 0.],
    );
    let mut copy: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    let mut broke_at = None;
    for t in 1..=30u32 {
        w.step_at(&void(), 0., t).unwrap();
        copy.step_at(&void(), 0., t).unwrap();
        assert_eq!(w, copy);
        if !w.broken_joints().is_empty() {
            broke_at = Some((t, w.broken_joints().to_vec()));
            // Checkpoint immediately on break tick and verify next tick clears it identically.
            let mut restored: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
            assert_eq!(restored, w);
            w.step_at(&void(), 0., t + 1).unwrap();
            restored.step_at(&void(), 0., t + 1).unwrap();
            assert_eq!(restored, w);
            assert!(w.broken_joints().is_empty());
            break;
        }
    }
    let (_, events) = broke_at.expect("breakable joint should snap under 49 N load");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id.as_deref(), Some("cord"));
    assert!(events[0].force > 25.0);
    assert!(!w.config().joints[0].enabled);
    // Weight now falls freely.
    let y_now = w.pose("weight").unwrap().translation[1];
    run(&mut w, &void(), 30);
    assert!(w.pose("weight").unwrap().translation[1] < y_now - 0.8);
}

#[test]
fn runtime_collision_filter_updates_group_and_replays() {
    let mut w = world([0., -9.81, 0.], vec![]);
    let floor = Body {
        kind: BodyKind::Static,
        ..body(cube(3., 0.1, 3.))
    };
    put(&mut w, "floor", floor, [0., -0.1, 0.]);
    put(&mut w, "base", Body { group: 7, ..body(sphere(0.25)) }, [0., 0.25, 0.]);
    put(&mut w, "drop", Body { group: 7, ..body(sphere(0.25)) }, [0., 1.0, 0.]);
    // Same group -> passes right through base to the floor.
    run(&mut w, &void(), 60);
    near(w.pose("drop").unwrap().translation[1], 0.25, 0.01);

    // Move drop back up and change its group so it collides with base.
    w.apply(
        "drop",
        BodyAction::Teleport {
            translation: [0., 1.0, 0.],
            rotation: IDENTITY,
        },
    )
    .unwrap();
    w.apply("drop", BodyAction::Velocity([0.; 3])).unwrap();
    w.apply(
        "drop",
        BodyAction::CollisionFilter {
            layer: None,
            mask: None,
            group: Some(8),
        },
    )
    .unwrap();
    let mut copy: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    run(&mut w, &void(), 60);
    run(&mut copy, &void(), 60);
    assert_eq!(w, copy);
    // Rests on top of base (~0.75 m) instead of falling to 0.25 m.
    assert!(w.pose("drop").unwrap().translation[1] > 0.65);
}

#[test]
fn rich_contact_events_report_compound_parts_surfaces_and_speeds() {
    let mut w = world([0., -9.81, 0.], vec![]);
    let floor = Body {
        kind: BodyKind::Static,
        friction: 0.9,
        surface: Some("oil".into()),
        ..body(cube(4., 0.1, 4.))
    };
    put(&mut w, "floor", floor, [0., -0.1, 0.]);

    // Two stacked convex boxes in one compound body: part 0 (bottom, "steel") and part 1 (top, "wood").
    let box_hull = |y0: f32, y1: f32| Shape::Convex {
        vertices: vec![
            [-0.15, y0, -0.15],
            [0.15, y0, -0.15],
            [0.15, y0, 0.15],
            [-0.15, y0, 0.15],
            [-0.15, y1, -0.15],
            [0.15, y1, -0.15],
            [0.15, y1, 0.15],
            [-0.15, y1, 0.15],
        ],
        triangles: vec![
            [0, 1, 2], [0, 2, 3],
            [4, 6, 5], [4, 7, 6],
            [0, 4, 5], [0, 5, 1],
            [1, 5, 6], [1, 6, 2],
            [2, 6, 7], [2, 7, 3],
            [3, 7, 4], [3, 4, 0],
        ],
    };
    let blade = Body {
        shape: Shape::Compound {
            parts: vec![box_hull(-0.2, 0.0), box_hull(0.0, 0.2)],
        },
        friction: 0.9,
        surface: Some("default".into()),
        part_surfaces: vec![Some("steel".into()), Some("wood".into())],
        velocity: [4.0, -3.0, 0.0],
        ..Default::default()
    };
    put(&mut w, "blade", blade, [0., 0.25, 0.]);

    let mut hit = None;
    for t in 1..=20u32 {
        w.step_at(&void(), 0., t).unwrap();
        if let Some(ev) = w.events().iter().find(|e| e.a == "blade" && e.b == "floor" && e.phase == ContactPhase::Begin) {
            hit = Some(ev.clone());
            // Verify checkpoint roundtrip preserves every rich contact field.
            let wire = serde_json::to_vec(&w).unwrap();
            let restored: Physics = serde_json::from_slice(&wire).unwrap();
            assert_eq!(restored, w);
            break;
        }
    }
    let ev = hit.expect("blade compound should strike floor");
    assert_eq!(ev.part_a, Some(0));
    assert_eq!(ev.surface_a.as_deref(), Some("steel"));
    assert_eq!(ev.surface_b.as_deref(), Some("oil"));
    assert!(ev.impulse > 0.5, "expected positive normal impulse, got {}", ev.impulse);
    assert!(ev.tangent_impulse > 0.1, "expected positive tangential friction impulse, got {}", ev.tangent_impulse);
    assert!(ev.closing_speed > 1.5, "expected positive closing speed, got {}", ev.closing_speed);
    assert!(ev.tangent_speed > 1.5, "expected positive tangent speed, got {}", ev.tangent_speed);
}

#[test]
fn single_tick_impact_impulse_breaks_joint_across_substeps() {
    let mut cfg = PhysicsConfig {
        gravity: [0., 0., 0.],
        substeps: 4,
        ..Default::default()
    };
    cfg.joints.push(Joint {
        id: Some("grip".into()),
        a: "hand".into(),
        b: "wand".into(),
        anchor_a: [0., 0., -0.2],
        anchor_b: [0., 0., 0.2],
        kind: JointKind::Fixed { rotation: [0., 0., 0., 1.] },
        break_force: Some(500.0),
        break_torque: Some(150.0),
        ..Default::default()
    });
    let mut w = Physics::new(cfg).unwrap();
    put(&mut w, "hand", Body { mass: 3.0, ..body(cube(0.1, 0.1, 0.1)) }, [0., 2., 0.]);
    put(&mut w, "wand", Body { mass: 0.5, ..body(cube(0.05, 0.05, 0.2)) }, [0., 2., -0.4]);

    // Gentle step keeps the grip intact.
    w.step_at(&void(), 0., 1).unwrap();
    assert!(w.broken_joints().is_empty());
    assert!(w.joint_reading(0).unwrap().enabled);

    // A sharp single-tick impact impulse spikes substep 1 above breakForce even though substeps 2..4 equalize velocities.
    w.apply("wand", BodyAction::Impulse([0., 40., -40.])).unwrap();
    w.step_at(&void(), 0., 2).unwrap();
    assert_eq!(w.broken_joints().len(), 1, "peak substep impulse should break joint");
    assert_eq!(w.broken_joints()[0].id.as_deref(), Some("grip"));
    assert!(w.broken_joints()[0].force > 500.0);
    assert!(!w.joint_reading(0).unwrap().enabled);
}

/// Two ropes hold a heavy ball between two posts, and both are far too short.
/// A third presses a light ball against it, which then spins ever faster.
#[test]
fn ropes_that_contradict_each_other_never_stop_the_world() {
    let mut w = free();
    let ball = |mass: f32| Body { mass, ..body(sphere(0.1)) };
    put(&mut w, "left", solid(sphere(0.1)), [1.36, 2.1, 4.48]);
    put(&mut w, "right", solid(sphere(0.1)), [1.2, 0.3, 3.44]);
    put(&mut w, "heavy", ball(100.), [4.32, 2.1, 5.84]);
    put(&mut w, "light", ball(0.1), [7.28, 1.5, 5.28]);
    for (a, b, length) in [("light", "heavy", 0.0614), ("heavy", "right", 0.0866), ("heavy", "left", 0.0651)] {
        let rope = link(a, b, [0.; 3], [0.; 3], JointKind::Rope { length });
        w.add_joint(Joint { contacts: true, ..rope }).unwrap();
    }
    let mut most = 0f32;
    for tick in 1..=600 {
        w.step_at(&void(), 0., tick).unwrap_or_else(|e| panic!("tick {tick}: {e}"));
        let spin = w.pose("light").unwrap().angular_velocity.map(f32::abs);
        most = spin.into_iter().fold(most, f32::max);
        if tick % 50 == 0 {
            let saved: Physics = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
            assert_eq!(saved, w, "tick {tick}");
        }
    }
    assert!(most > 900. && most <= MAX_SPIN, "the scene no longer comes near the bound, {most} rad/s");
    assert!(vec(w.pose("light").unwrap().translation).length() < 100.);
}

/// What drives a body past the largest speed or spin leaves it at that, with
/// its direction, also until it stops at the edge of the world.
#[test]
fn speed_and_spin_stay_within_their_bounds() {
    let mut w = free();
    put(&mut w, "a", body(sphere(0.1)), [0.; 3]);
    w.apply("a", BodyAction::Force([3e7, -4e7, 0.])).unwrap();
    w.apply("a", BodyAction::Torque([0., 0., 1e7])).unwrap();
    w.step(&void(), 0.).unwrap();
    let pose = w.pose("a").unwrap();
    assert_eq!(pose.velocity, [0.75 * MAX_SPEED, -MAX_SPEED, 0.]);
    assert_eq!(pose.angular_velocity, [0., 0., MAX_SPIN]);
    for _ in 0..700 {
        w.step(&void(), 0.).unwrap();
    }
    let pose = w.pose("a").unwrap();
    assert!((-MAX_POSITION..=-EDGE).contains(&pose.translation[1]), "{:?}", pose.translation);
    assert!(pose.sleeping && pose.velocity == [0.; 3] && pose.angular_velocity == [0.; 3]);
}

/// Whatever falls out of the world stops at its edge, alone, on a rope, on
/// another body or on a moving one. A push brings it back.
#[test]
fn what_leaves_the_world_stays_at_its_edge() {
    let mut w = Physics::default();
    let start = -EDGE + 40.;
    for (id, x) in [("alone", 0.), ("left", 10.), ("right", 11.), ("low", 20.), ("rider", 40.)] {
        put(&mut w, id, body(cube(0.5, 0.5, 0.5)), [x, start, 0.]);
    }
    put(&mut w, "high", body(cube(0.5, 0.5, 0.5)), [20., start + 1.01, 0.]);
    let lift = Body { kind: BodyKind::Kinematic, velocity: [0., -20., 0.], ..body(cube(2., 0.5, 2.)) };
    put(&mut w, "lift", lift, [40., start - 1.01, 0.]);
    w.apply("rider", BodyAction::Frame(Some("lift".into()))).unwrap();
    w.add_joint(link("left", "right", [0.; 3], [0.; 3], JointKind::Rope { length: 2. })).unwrap();
    put(&mut w, "walker", Body { kind: BodyKind::Kinematic, ..body(sphere(0.5)) }, [60., start, 0.]);
    let fall = BodyAction::MoveAndSlide(CharacterMove { displacement: [0., -1., 0.], ..Default::default() });
    let mut other = w.clone();
    for tick in 1..=600 {
        w.apply("walker", fall.clone()).unwrap();
        w.step_at(&void(), 0., tick).unwrap_or_else(|e| panic!("tick {tick}: {e}"));
        if tick % 100 == 0 {
            let saved: Physics = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
            assert_eq!(saved, w, "tick {tick}");
        }
    }
    for (id, pose) in w.poses() {
        let y = pose.translation[1];
        assert!(-y >= EDGE - 2. && -y < EDGE + 100., "{id} at {y}");
        // One on top of another slides off it and stops later.
        assert!(pose.sleeping || ["lift", "walker", "low", "high"].contains(&id), "{id} is awake");
    }
    // A save from the middle goes on in the same way.
    for tick in 1..=600 {
        if tick == 200 {
            other = serde_json::from_str(&serde_json::to_string(&other).unwrap()).unwrap();
        }
        other.apply("walker", fall.clone()).unwrap();
        other.step_at(&void(), 0., tick).unwrap();
    }
    assert_eq!(other, w);
    let before = w.pose("alone").unwrap().translation[1];
    w.apply("alone", BodyAction::Impulse([0., 30., 0.])).unwrap();
    for tick in 601..=630 {
        w.step_at(&void(), 0., tick).unwrap();
    }
    assert!(w.pose("alone").unwrap().translation[1] > before + 1.);
}
