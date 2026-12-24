//! Joints that end their passes early must break as they would with all passes.
use super::*;
use crate::physics::joint_solver::{JointPasses, tests::PASSES};

/// Links of 1 kg that hang from a pin and swing, the last of `load` kg.
fn chain(links: usize, load: f32, speed: f32) -> Physics {
    let name = |i: usize| format!("link{i:02}");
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
        let link = Body {
            mass: if i + 1 == links { load } else { 1. },
            velocity: [speed, 0., 0.],
            ..body(capsule(0.04, 0.11))
        };
        w.insert(&name(i), &link, [0., -0.15 - 0.3 * i as f32, 0.], IDENTITY).unwrap();
    }
    w
}

/// Every joint that breaks within 120 ticks above `force` newtons or `torque`
/// newton metres: the tick, the joint, its force and its torque. A blow pulls
/// at the end of a chain in tick 60.
fn breaks(mut w: Physics, force: Option<f32>, torque: Option<f32>, all_passes: bool) -> Vec<(u32, usize, [f32; 2])> {
    let joints = w.config().joints.len();
    for joint in 0..joints {
        w.set_joint_break(joint, force, torque).unwrap();
    }
    let passes = JointPasses::new(w.config().iterations);
    PASSES.set(all_passes.then_some(JointPasses { settled: 0., ..passes }));
    let end = format!("link{:02}", joints - 1);
    let mut broken = vec![];
    for tick in 1..=120 {
        if tick == 60 && w.pose(&end).is_some() {
            w.apply(&end, BodyAction::Impulse([0., -5., 0.])).unwrap();
        }
        w.step_at(&void(), 0., tick).unwrap();
        broken.extend(w.broken_joints().iter().map(|b| (tick, b.index, [b.force, b.torque])));
    }
    PASSES.set(None);
    broken
}

#[test]
fn a_joint_breaks_just_above_the_weight_that_it_holds() {
    // 5 kg weigh 49.05 N. The blow comes later.
    let first = |limit| breaks(chain(1, 5., 0.), Some(limit), None, false)[0].0;
    assert_eq!([first(48.8), first(49.3)], [1, 60]);
}

#[test]
fn joints_break_as_they_would_with_all_passes() {
    let rod = || chain(1, 5., 1.);
    let heavy = || chain(17, 20., 1.);
    let scenes: [(&dyn Fn() -> Physics, Option<f32>, Option<f32>); 7] = [
        (&rod, Some(500.), None),
        (&heavy, Some(600.), None),
        (&heavy, Some(900.), None),
        (&ragdoll_tests::fall, Some(1000.), None),
        (&ragdoll_tests::fall, Some(3000.), None),
        (&ragdoll_tests::fall, None, Some(100.)),
        (&ragdoll_tests::fall, None, Some(300.)),
    ];
    for (scene, force, torque) in scenes {
        let [early, all] = [false, true].map(|all| breaks(scene(), force, torque, all));
        let order = |broken: &[(u32, usize, [f32; 2])]| broken.iter().map(|b| (b.0, b.1)).collect::<Vec<_>>();
        assert!(!early.is_empty());
        assert_eq!(order(&early), order(&all));
        for ((_, joint, early), (.., all)) in early.iter().zip(&all) {
            for (early, all) in early.iter().zip(all) {
                assert!((early - all).abs() < 0.01 * all + 0.1, "joint {joint}: {early} against {all}");
            }
        }
    }
}
