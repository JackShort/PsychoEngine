//! A humanoid assembled from a Mixamo-style skeleton, dropped onto steps in
//! a headless world, then driven to a pose.
use super::*;
use crate::physics::joints::wrap;
use crate::physics::motion::rotation_delta;
use crate::physics::ragdoll::*;

/// A T-pose facing +Z, 1.78 m tall, with the usual helper bones.
fn skeleton() -> Vec<Bone> {
    let mut bones: Vec<Bone> = vec![];
    let mut add = |name: &str, parent: Option<&str>, at: [f32; 3]| {
        let parent = parent.map(|p| bones.iter().position(|b| b.name == format!("mixamorig:{p}")).unwrap());
        bones.push(Bone {
            name: format!("mixamorig:{name}"),
            parent,
            translation: at,
            // Not the body frame, so the bone-to-body offset is exercised.
            rotation: Q::from_rotation_y(0.3).to_array().map(|x| x as f32),
        });
    };
    add("Hips", None, [0., 1., 0.]);
    add("Spine", Some("Hips"), [0., 1.1, 0.]);
    add("Spine1", Some("Spine"), [0., 1.22, 0.]);
    add("Spine2", Some("Spine1"), [0., 1.34, 0.]);
    add("Neck", Some("Spine2"), [0., 1.5, 0.]);
    add("Head", Some("Neck"), [0., 1.58, 0.]);
    add("HeadTop_End", Some("Head"), [0., 1.78, 0.]);
    for (side, x) in [("Left", 1f32), ("Right", -1.)] {
        add(&format!("{side}Shoulder"), Some("Spine2"), [0.06 * x, 1.46, 0.]);
        add(&format!("{side}Arm"), Some(&format!("{side}Shoulder")), [0.18 * x, 1.46, 0.]);
        add(&format!("{side}ForeArm"), Some(&format!("{side}Arm")), [0.46 * x, 1.46, 0.]);
        add(&format!("{side}Hand"), Some(&format!("{side}ForeArm")), [0.72 * x, 1.46, 0.]);
        add(&format!("{side}HandMiddle1"), Some(&format!("{side}Hand")), [0.81 * x, 1.46, 0.]);
        add(&format!("{side}UpLeg"), Some("Hips"), [0.09 * x, 0.93, 0.]);
        add(&format!("{side}Leg"), Some(&format!("{side}UpLeg")), [0.09 * x, 0.5, 0.]);
        add(&format!("{side}Foot"), Some(&format!("{side}Leg")), [0.09 * x, 0.08, 0.]);
        add(&format!("{side}ToeBase"), Some(&format!("{side}Foot")), [0.09 * x, 0., 0.14]);
    }
    bones
}

/// Forward kinematics: world bone poses under a root transform, with extra
/// local rotations on named bones.
fn posed(bones: &[Bone], root: (V, Q), bends: &[(&str, Q)]) -> Vec<BonePose> {
    let mut world: Vec<(V, Q)> = vec![];
    for (i, bone) in bones.iter().enumerate() {
        let (rest_p, rest_q) = (vec(bone.translation), quat(bone.rotation));
        let bend = bends
            .iter()
            .find(|(name, _)| bone.name.ends_with(name))
            .map_or(Q::IDENTITY, |(_, q)| *q);
        let pose = match bone.parent {
            None => (root.0 + root.1 * rest_p, root.1 * bend * rest_q),
            Some(p) => {
                let (pp, pq) = (vec(bones[p].translation), quat(bones[p].rotation));
                let local_p = pq.conjugate() * (rest_p - pp);
                // The bend turns the bone in model axes about its own origin.
                let local_q = pq.conjugate() * bend * rest_q;
                (world[p].0 + world[p].1 * local_p, (world[p].1 * local_q).normalize())
            }
        };
        world.push(pose);
        let _ = i;
    }
    world.into_iter().map(|(p, q)| (arr(p), q.to_array().map(|x| x as f32))).collect()
}

fn flat() -> Terrain {
    Terrain { form: Landform::Flat, ..Default::default() }
}

/// How far each joint sits outside its limits, in radians, and the widest
/// anchor separation in metres.
fn violation(w: &Physics) -> (f32, f32) {
    let mut angle = 0f32;
    let mut gap = 0f32;
    for (index, joint) in w.config().joints.iter().enumerate() {
        let r = w.joint_reading(index).unwrap();
        gap = gap.max(r.separation);
        let outside = |value: f32, [low, high]: [f32; 2]| {
            let middle = 0.5 * (low + high);
            let value = middle + wrap(f64::from(value - middle)) as f32;
            (low - value).max(value - high).max(0.)
        };
        match joint.kind {
            JointKind::Hinge { limits: Some(range), .. } => angle = angle.max(outside(r.angle.unwrap(), range)),
            JointKind::ConeTwist { swing, twist: Some(range), .. } => {
                angle = angle.max(r.swing.unwrap() - swing).max(outside(r.twist.unwrap(), range));
            }
            _ => {}
        }
    }
    (angle, gap)
}

#[test]
fn a_named_skeleton_becomes_sixteen_parts_on_fifteen_joints() {
    let bones = skeleton();
    let doll = Ragdoll::assemble(&bones, &Options::default()).unwrap();
    let names = doll.parts.iter().map(|p| p.name.trim_start_matches("mixamorig:")).collect::<Vec<_>>();
    assert_eq!(names, [
        "Hips", "Spine", "Spine2", "Head", "LeftArm", "LeftForeArm", "LeftHand", "LeftUpLeg", "LeftLeg",
        "LeftFoot", "RightArm", "RightForeArm", "RightHand", "RightUpLeg", "RightLeg", "RightFoot",
    ][..names.len()]);
    assert_eq!(doll.parts.len(), 16);
    assert_eq!(doll.joints.len(), 15);
    let mass = doll.parts.iter().map(|p| p.body.mass).sum::<f32>();
    assert!((mass - 75.).abs() < 0.001, "{mass}");
    let part = |name: &str| doll.parts.iter().find(|p| p.name.ends_with(name)).unwrap();
    assert_eq!(part("Spine2").region, Region::Chest);
    assert_eq!(part("LeftArm").parent, doll.parts.iter().position(|p| p.region == Region::Chest));
    // Knees and elbows are hinges that start straight and only flex.
    for name in ["LeftLeg", "RightLeg", "LeftForeArm", "RightForeArm"] {
        let joint = &doll.joints[part(name).joint.unwrap()];
        let JointKind::Hinge { limits: Some([low, high]), spring: Some(s), .. } = joint.kind else {
            panic!("{name} is not a limited hinge")
        };
        assert!(s.rest - low < 0.051 && high - s.rest > 2.3, "{name}: {low} {} {high}", s.rest);
    }
    // Every joint starts inside its limits with closed anchors.
    let mut w = Physics::new(PhysicsConfig { gravity: [0.; 3], ..Default::default() }).unwrap();
    doll.install(&mut w, [0., 0., 0.], IDENTITY, true).unwrap();
    w.validate().unwrap();
    let (angle, gap) = violation(&w);
    assert!(angle < 1e-5 && gap < 1e-5, "rest pose violates limits by {angle} rad, {gap} m");
    // The bone poses read back are the rest poses that went in.
    for (bone, (p, q), ..) in doll.pose(&w).unwrap() {
        assert!((vec(p) - vec(bones[bone].translation)).length() < 1e-5);
        assert!(rotation_delta(quat(q), quat(bones[bone].rotation)).length() < 1e-5);
    }
    // The description is plain data.
    let json = serde_json::to_string(&doll).unwrap();
    assert_eq!(serde_json::from_str::<Ragdoll>(&json).unwrap(), doll);
    // A rig's nodes give the same bones.
    let mut rig = crate::visual::evaluator::Rig::default();
    for bone in &bones {
        let parent = bone.parent.map(|p| (vec(bones[p].translation), quat(bones[p].rotation)));
        let (pp, pq) = parent.unwrap_or((V::ZERO, Q::IDENTITY));
        rig.nodes.push(crate::visual::evaluator::Node {
            name: bone.name.clone(),
            parent: bone.parent,
            rest: crate::visual::evaluator::Local {
                translation: arr(pq.conjugate() * (vec(bone.translation) - pp)),
                rotation: (pq.conjugate() * quat(bone.rotation)).to_array().map(|x| x as f32),
                scale: [1.; 3],
            },
            matrix: None,
        });
    }
    for (a, b) in Bone::from_rig(&rig).iter().zip(&bones) {
        assert!((vec(a.translation) - vec(b.translation)).length() < 1e-5, "{}", a.name);
    }
    // Unnamed skeletons are mapped explicitly.
    let plain = vec![
        Bone { name: "a".into(), parent: None, translation: [0., 1., 0.], rotation: IDENTITY },
        Bone { name: "b".into(), parent: Some(0), translation: [0., 1.4, 0.], rotation: IDENTITY },
    ];
    assert!(Ragdoll::assemble(&plain, &Options::default()).is_err());
    let regions = [("a".to_owned(), Some(Region::Pelvis)), ("b".to_owned(), Some(Region::Head))].into();
    let mapped = Ragdoll::assemble(&plain, &Options { regions, ..Default::default() }).unwrap();
    assert_eq!(mapped.parts.len(), 2);
}

/// Soldiers are often modelled with their weapon in hand. Their elbows are bent
/// across the chest at rest, not straight ahead.
#[test]
fn arms_bent_across_the_chest_flex_about_their_own_axis() {
    // Elbow and hand of the right arm: low and wide at a pistol grip, high in
    // front of the chest, folded right back, and behind the back.
    let holds: [([f32; 3], [f32; 3]); 4] = [
        ([-0.316, 1.139, 0.056], [-0.174, 1.211, 0.25]),
        ([-0.293, 1.182, 0.129], [-0.109, 1.329, 0.264]),
        ([-0.2, 1.13, 0.09], [-0.12, 1.36, 0.16]),
        ([-0.3, 1.16, -0.12], [-0.05, 1.12, -0.2]),
    ];
    for (elbow, hand) in holds {
        let mirrored = |[x, y, z]: [f32; 3]| [-x, y, z];
        let mut bones = vec![];
        let mut add = |name: &str, parent: Option<usize>, translation: [f32; 3]| {
            bones.push(Bone { name: name.into(), parent, translation, rotation: IDENTITY });
        };
        add("pelvis", None, [0., 0.93, 0.]);
        add("spine", Some(0), [0., 1.12, 0.]);
        add("head", Some(1), [0., 1.58, 0.1]);
        add("upperarm_r", Some(1), [-0.18, 1.4, 0.05]);
        add("lowerarm_r", Some(3), elbow);
        add("hand_r", Some(4), hand);
        add("upperarm_l", Some(1), [0.18, 1.4, 0.05]);
        add("lowerarm_l", Some(6), mirrored(elbow));
        add("hand_l", Some(7), mirrored(hand));
        add("thigh_r", Some(0), [-0.12, 0.93, 0.]);
        add("calf_r", Some(9), [-0.15, 0.51, 0.05]);
        add("foot_r", Some(10), [-0.15, 0.09, 0.]);
        let doll = Ragdoll::assemble(&bones, &Options { forward: Some([0., 0., 1.]), ..Default::default() })
            .unwrap_or_else(|e| panic!("{hand:?}: {e}"));
        for side in ["r", "l"] {
            let index = |name: &str| doll.parts.iter().position(|p| p.name == format!("{name}_{side}")).unwrap();
            let (upper, lower) = (&doll.parts[index("upperarm")], &doll.parts[index("lowerarm")]);
            let JointKind::Hinge { axis_b, limits: Some([low, high]), .. } = doll.joints[lower.joint.unwrap()].kind else {
                panic!("the elbow is not a limited hinge")
            };
            // The forearm turns in the plane of the bent arm.
            let along = |p: &Part| quat(p.rotation) * V::Y;
            let axis = quat(upper.rotation) * vec(axis_b);
            assert!(axis.dot(along(lower)).abs() < 1e-5 && axis.dot(along(upper)).abs() < 1e-5, "{hand:?}");
            // From 0.05 rad past straight to 2.5 rad of flexion, or as far as
            // the rest pose is folded.
            assert!((2.549..3.2).contains(&(high - low)), "{hand:?}: {low} to {high}");
        }
        let mut w = Physics::new(PhysicsConfig { gravity: [0.; 3], ..Default::default() }).unwrap();
        doll.install(&mut w, [0.; 3], IDENTITY, true).unwrap();
        w.validate().unwrap();
        let (angle, gap) = violation(&w);
        assert!(angle < 1e-5 && gap < 1e-5, "{hand:?} violates limits by {angle} rad, {gap} m");
    }
}

/// Steps to tumble down, a ragdoll waiting disabled, and a crate.
fn scene() -> (Physics, Ragdoll, Vec<Bone>) {
    let bones = skeleton();
    let doll = Ragdoll::assemble(&bones, &Options { prefix: "hero".into(), ..Default::default() }).unwrap();
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for (i, (z, top)) in [(0.6f32, 0.9f32), (1.2, 0.6), (1.8, 0.3)].into_iter().enumerate() {
        let step = Body {
            kind: BodyKind::Static,
            shape: Shape::Box { half_extents: [1.5, top / 2., 0.3] },
            ..Default::default()
        };
        w.insert(&format!("step{i}"), &step, [0., top / 2., z], IDENTITY).unwrap();
    }
    let landing = Body {
        kind: BodyKind::Static,
        shape: Shape::Box { half_extents: [1.5, 0.6, 0.6] },
        ..Default::default()
    };
    w.insert("landing", &landing, [0., 0.6, -0.3], IDENTITY).unwrap();
    let crate_ = Body { shape: Shape::Box { half_extents: [0.2; 3] }, mass: 8., ..Default::default() };
    w.insert("crate", &crate_, [0.3, 0.2, 2.6], IDENTITY).unwrap();
    doll.install(&mut w, [0., 1.2, 0.], IDENTITY, false).unwrap();
    w.validate().unwrap();
    (w, doll, bones)
}

/// The character walks off the landing: leaning forward, one knee bent,
/// moving at 2.4 m/s when physics takes over.
fn walking(bones: &[Bone], tick: i32) -> Vec<BonePose> {
    let lean = Q::from_rotation_x(0.25);
    let at = dvec3(0., 1.2, -0.2 + 0.04 * f64::from(tick));
    posed(bones, (at, lean), &[
        ("LeftLeg", Q::from_rotation_x(0.9)),
        ("RightForeArm", Q::from_rotation_y(0.8)),
        ("LeftArm", Q::from_rotation_z(-1.1)),
        ("RightArm", Q::from_rotation_z(1.1)),
    ])
}

#[test]
fn a_character_switches_to_a_ragdoll_and_falls_down_steps() {
    let (mut w, doll, bones) = scene();
    let terrain = flat();
    // Disabled, the ragdoll is inert.
    run(&mut w, &terrain, 30);
    assert!(!doll.active(&w));
    assert!(w.events().iter().all(|e| !e.a.starts_with("hero") && !e.b.starts_with("hero")));

    doll.enter(&mut w, &walking(&bones, 0), Some(&walking(&bones, -1))).unwrap();
    assert!(doll.active(&w));
    let hips = w.pose("hero.mixamorig_Hips").unwrap();
    near(hips.velocity[2], 2.4, 0.001);
    // The switch starts inside every limit: the walk is a legal pose.
    let (angle, gap) = violation(&w);
    assert!(angle < 1e-4 && gap < 1e-4, "entered {angle} rad, {gap} m outside");

    // The 1.2 m fall ends in impacts near 8 m/s. Joints may give for a
    // tick or two there and must be closed again once the tumble is over.
    let (mut impact_angle, mut impact_gap) = (0f32, 0f32);
    let (mut rest_angle, mut rest_gap) = (0f32, 0f32);
    let mut lowest = f32::MAX;
    let mut settled = None;
    for tick in 0..900 {
        run(&mut w, &terrain, 1);
        let (angle, gap) = violation(&w);
        if tick < 240 {
            impact_angle = impact_angle.max(angle);
            impact_gap = impact_gap.max(gap);
        } else {
            rest_angle = rest_angle.max(angle);
            rest_gap = rest_gap.max(gap);
        }
        for part in &doll.parts {
            lowest = lowest.min(w.pose(&part.id).unwrap().translation[1]);
        }
        if settled.is_none() && doll.parts.iter().all(|p| w.pose(&p.id).unwrap().sleeping) {
            settled = Some(tick);
        }
    }
    eprintln!("ragdoll fall: on impact limits gave {impact_angle} rad and anchors {impact_gap} m, at rest {rest_angle} rad and {rest_gap} m, lowest centre {lowest} m, asleep at tick {settled:?}");
    assert!(impact_angle < 0.1, "a limit gave way by {impact_angle} rad");
    assert!(impact_gap < 0.025, "a joint opened by {impact_gap} m");
    assert!(rest_angle < 0.002 && rest_gap < 0.0005, "at rest {rest_angle} rad, {rest_gap} m");
    // Nothing tunnelled through the ground or the steps' footing.
    assert!(lowest > 0.02, "a part sank to {lowest}");
    // It travelled down the steps and came to rest.
    let hips = w.pose("hero.mixamorig_Hips").unwrap();
    assert!(hips.translation[2] > 0.5 && hips.translation[1] < 1.1, "hips ended at {:?}", hips.translation);
    assert!(settled.is_some(), "the ragdoll never fell asleep");

    // Handing back to animation removes it from the world again.
    doll.exit(&mut w).unwrap();
    run(&mut w, &terrain, 2);
    assert!(!doll.active(&w));
    assert!(w.events().iter().all(|e| !e.a.starts_with("hero") && !e.b.starts_with("hero")));
}

#[test]
fn the_fall_replays_and_restores_bit_for_bit() {
    let terrain = flat();
    let digest = |restore: bool| {
        let (mut w, doll, bones) = scene();
        run(&mut w, &terrain, 5);
        doll.enter(&mut w, &walking(&bones, 0), Some(&walking(&bones, -1))).unwrap();
        for tick in 0..420 {
            if tick == 200 {
                w.apply("hero.mixamorig_Spine2", BodyAction::Impulse([30., 60., 0.])).unwrap();
            }
            run(&mut w, &terrain, 1);
            if restore && tick % 41 == 7 {
                let json = serde_json::to_vec(&w).unwrap();
                w = serde_json::from_slice(&json).unwrap();
            }
        }
        crate::fingerprint(&w)
    };
    let first = digest(false);
    assert_eq!(first, digest(false));
    assert_eq!(first, digest(true));
}

#[test]
fn a_driven_ragdoll_reaches_and_holds_a_pose() {
    let bones = skeleton();
    let doll = Ragdoll::assemble(&bones, &Options::default()).unwrap();
    let mut w = Physics::new(PhysicsConfig { gravity: [0.; 3], ..Default::default() }).unwrap();
    doll.install(&mut w, [0., 0., 0.], IDENTITY, true).unwrap();
    let root = (V::ZERO, Q::IDENTITY);
    let target = posed(&bones, root, &[
        ("LeftLeg", Q::from_rotation_x(1.2)),
        ("RightUpLeg", Q::from_rotation_x(-0.7)),
        ("LeftForeArm", Q::from_rotation_y(-1.3)),
        ("RightArm", Q::from_rotation_z(0.9)),
        ("Head", Q::from_rotation_y(0.4)),
    ]);
    let drive = Drive { frequency: 3., damping_ratio: 1., max_acceleration: 0. };
    doll.drive(&mut w, Some((&target, drive))).unwrap();
    run(&mut w, &void(), 360);
    // Compare each bone's rotation relative to its parent part with the target's.
    let reached = doll.pose(&w).unwrap();
    let mut worst = 0f64;
    for (index, part) in doll.parts.iter().enumerate() {
        let Some(parent) = part.parent else { continue };
        let relative = |child: [f32; 4], parent: [f32; 4]| quat(parent).conjugate() * quat(child);
        let got = relative(reached[index].1.1, reached[parent].1.1);
        let want = relative(target[part.bone].1, target[doll.parts[parent].bone].1);
        worst = worst.max(rotation_delta(got, want).length());
    }
    eprintln!("driven ragdoll: worst joint error {worst} rad");
    assert!(worst < 0.02, "a joint is {worst} rad from its target");
    let (angle, gap) = violation(&w);
    assert!(angle < 0.01 && gap < 0.001, "{angle} {gap}");
    // Limp again, the springs are gone and the doll keeps only damping.
    doll.drive(&mut w, None).unwrap();
    let limp = w.config().joints.iter().all(|j| match j.kind {
        JointKind::Hinge { spring, .. } | JointKind::ConeTwist { spring, .. } => spring.is_some_and(|s| s.stiffness == 0.),
        _ => false,
    });
    assert!(limp);
    assert!(doll.drive(&mut w, Some((&target, Drive { frequency: 99., ..drive }))).is_err());
}

#[test]
fn a_ragdoll_calms_down_on_its_stops() {
    // Held at the hips, it lies on its back or its front in the air. Limbs
    // that swing free calm down slowly, but never gain speed.
    for (side, load) in [(-1., 0.), (1., 0.), (-1., 40.)] {
        let doll = Ragdoll::assemble(&skeleton(), &Options::default()).unwrap();
        let mut w = Physics::new(PhysicsConfig::default()).unwrap();
        let turn = Q::from_rotation_x(side * std::f64::consts::FRAC_PI_2);
        doll.install(&mut w, [0., 3., 0.], turn.to_array().map(|x| x as f32), true).unwrap();
        let hips = &doll.parts[0].id;
        let pose = w.pose(hips).unwrap().clone();
        w.insert("hook", &solid(sphere(0.01)), pose.translation, pose.rotation).unwrap();
        let hold = JointKind::Fixed { rotation: IDENTITY };
        w.add_joint(Joint { a: hips.clone(), b: "hook".into(), kind: hold, ..Joint::default() }).unwrap();
        for part in doll.parts.iter().filter(|p| load > 0. && (p.name.ends_with("Hand") || p.name.ends_with("Foot"))) {
            let id = format!("weight{}", part.bone);
            let weight = Body { mass: load, group: part.body.group, ..body(sphere(0.1)) };
            w.insert(&id, &weight, w.pose(&part.id).unwrap().translation, IDENTITY).unwrap();
            w.add_joint(Joint { a: id, b: part.id.clone(), ..Joint::default() }).unwrap();
        }
        let mut before = f64::INFINITY;
        for second in (4..=20).step_by(4) {
            let mut most = 0f64;
            for _ in 0..240 {
                run(&mut w, &void(), 1);
                most = w.poses().map(|(_, pose)| vec(pose.velocity).length()).fold(most, f64::max);
            }
            assert!(most < 0.95 * before, "{load} kg: {most} m/s after {second} s, {before} before");
            before = most;
        }
        let (angle, gap) = violation(&w);
        assert!(angle < 0.001 && gap < 0.0005, "{load} kg: {angle} rad, {gap} m");
    }
}

/// A ragdoll that drops two metres onto the ground.
pub(super) fn fall() -> Physics {
    let doll = Ragdoll::assemble(&skeleton(), &Options::default()).unwrap();
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    w.insert("ground", &solid(cube(5., 0.5, 5.)), [0., -0.5, 0.], IDENTITY).unwrap();
    doll.install(&mut w, [0., 2., 0.], IDENTITY, true).unwrap();
    w
}

/// Enough moving box pairs for several contact workers, with ragdolls
/// falling among them.
fn crowd() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for i in 0..960 {
        let (column, level) = (i / 4, (i % 4) as f32);
        let at = [(column % 16) as f32 * 0.8 - 6., 0.3 + level * 0.56, (column / 16) as f32 * 0.8 - 6.];
        let tilt = Q::from_rotation_y(0.1 * level as f64).to_array().map(|x| x as f32);
        w.insert(&format!("box{i:04}"), &body(cube(0.25, 0.25, 0.25)), at, tilt).unwrap();
    }
    let bones = skeleton();
    for i in 0..4u32 {
        let options = Options { prefix: format!("doll{i}"), group: i + 1, ..Default::default() };
        let doll = Ragdoll::assemble(&bones, &options).unwrap();
        doll.install(&mut w, [i as f32 * 2.5 - 4., 2.6, 0.3 * i as f32], IDENTITY, true).unwrap();
    }
    w.validate().unwrap();
    w
}

#[test]
fn thread_count_never_changes_a_result() {
    let _turn = thread_turn();
    let terrain = flat();
    let run_with = |threads: usize| {
        crate::physics::set_threads(threads);
        let mut w = crowd();
        let mut digests = vec![];
        for _ in 0..4 {
            run(&mut w, &terrain, 6);
            digests.push(crate::fingerprint(&w));
        }
        digests
    };
    let single = run_with(1);
    for threads in [2, 3, 8] {
        assert_eq!(run_with(threads), single, "{threads} threads diverged");
    }
    // Zero restores the automatic count.
    crate::physics::set_threads(0);
    assert!(crate::physics::threads() >= 1);
    assert_eq!(run_with(0), single);
    crate::physics::set_threads(0);
}

/// The character starts a ragdoll on tick 20 and lets go on tick 140.
const LINKED: &str = r#"function step(f){
    const a=f.actors.actor
    const r=a.animation?a.animation.ragdoll:null
    const animation={graph:{id:"hero"}}
    if(f.tick>=20&&f.tick<140) animation.ragdoll={active:true,blendIn:0.1}
    if(f.tick>=140) animation.ragdoll={active:false,blendOut:0.2,getUp:{node:"mixamorig:Hips",up:"jump",down:"walk"}}
    return {state:{phase:r?r.phase:"",weight:r?r.weight:-1},actors:{actor:{animation}}}
} return {step}"#;

/// The animation fixture's character with a kinematic body in the ragdoll's
/// group, standing at (1, 0, 2), and a linked ragdoll waiting disabled ten
/// metres away.
fn linked_project() -> (crate::Project, Ragdoll) {
    use serde_json::json;
    let mut p = crate::visual::graph::tests::scripted();
    let doll = Ragdoll::assemble(&skeleton(), &Options { prefix: "hero".into(), group: 1, ..Default::default() }).unwrap();
    let mut entities = p.scene.entities.iter().map(|e| serde_json::to_value(e).unwrap()).collect::<Vec<_>>();
    let actor = entities.iter_mut().find(|e| e["id"] == "actor").unwrap();
    actor["components"]["Transform"] = json!({"translation":[1, 0, 2]});
    actor["components"]["Body"] = json!({"kind":"kinematic","group":1,"shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}});
    for part in &doll.parts {
        // Stored out of the way, so the start has to place them.
        let at = [part.translation[0] + 11., part.translation[1], part.translation[2] + 2.];
        let body = Body { enabled: false, ..part.body.clone() };
        entities.push(json!({"id":part.id,"name":part.name,"components":{
            "Transform":{"translation":at,"rotation":part.rotation},"Body":body}}));
    }
    p.scene.entities = serde_json::from_value(json!(entities)).unwrap();
    let mut play = serde_json::to_value(p.game.play.as_ref().unwrap()).unwrap();
    play["physics"] = json!({"joints":doll.joints,"ragdolls":[doll.link("actor")]});
    p.game.play = Some(serde_json::from_value(play).unwrap());
    (p, doll)
}

#[test]
fn an_animated_character_switches_into_its_linked_ragdoll_and_back() {
    use crate::visual::ragdoll::Phase;
    let (mut p, doll) = linked_project();
    let mut run = crate::visual::graph::tests::start(&mut p, LINKED, 400);
    let frame = |run: &crate::Run| run.state.play.as_ref().unwrap().clone();
    let enabled = |run: &crate::Run, id: &str| frame(run).physics.pose(id).unwrap().enabled;
    let hips = &doll.parts[0];
    run.advance(19).unwrap();
    assert!(!enabled(&run, &hips.id) && enabled(&run, "actor"));
    assert!(frame(&run).poses["actor"].animation.as_ref().unwrap().ragdoll.is_none());

    // Tick 20 switches the bodies on at the rest pose under the actor, which
    // keeps its own body and stays visible. Physics supplies every part's
    // node, the root with a position.
    run.advance(1).unwrap();
    let f = frame(&run);
    assert!(doll.parts.iter().all(|part| f.physics.pose(&part.id).unwrap().enabled));
    assert!(enabled(&run, "actor") && run.state.presentation("actor", 1.).unwrap().visible);
    let live = f.poses["actor"].animation.as_ref().unwrap().ragdoll.clone().unwrap();
    assert_eq!((live.phase, live.weight, live.bones.len()), (Phase::Simulated, 0., doll.parts.len()));
    assert_eq!(live.bones[0].node, "mixamorig:Hips");
    let at = live.bones[0].translation.unwrap();
    assert!((glam::Vec3::from_array(at) - glam::Vec3::new(1., 1., 2.)).length() < 0.01, "hips at {at:?}");
    assert!(live.bones[1..].iter().all(|b| b.translation.is_none()));

    // The limp body falls and the supplied bones follow the bodies.
    run.advance(119).unwrap();
    let f = frame(&run);
    let live = f.poses["actor"].animation.as_ref().unwrap().ragdoll.clone().unwrap();
    assert_eq!(live.weight, 1.);
    let read = doll.pose(&f.physics).unwrap();
    let (bone_at, bone_turn) = read[0].1;
    assert_eq!(live.bones[0].translation, Some(bone_at));
    assert!(glam::Quat::from_array(live.bones[0].rotation).dot(glam::Quat::from_array(bone_turn)).abs() > 0.99999);
    assert!(bone_at[1] < 0.5, "the hips are still {} m up", bone_at[1]);

    // Tick 140 lets go: the bodies switch off and the animation side
    // freezes the last supplied pose.
    run.advance(1).unwrap();
    let held = frame(&run).poses["actor"].animation.as_ref().unwrap().ragdoll.clone().unwrap();
    assert_eq!(held.phase, Phase::Recovering);
    assert_eq!(held.bones, live.bones);
    assert!(!enabled(&run, &hips.id) && enabled(&run, "actor"));

    // The whole exchange replays and restores bit for bit.
    run.advance(30).unwrap();
    let digest = run.state.digest();
    let tick = run.state.tick;
    run.seek(60).unwrap();
    run.advance(tick - 60).unwrap();
    assert_eq!(run.state.digest(), digest);
}

#[test]
fn links_are_validated_with_the_configuration() {
    let doll = Ragdoll::assemble(&skeleton(), &Options::default()).unwrap();
    let config = |ragdolls: Vec<Link>| PhysicsConfig { ragdolls, ..Default::default() }.validate();
    config(vec![doll.link("hero")]).unwrap();
    // One actor or body linked twice, the actor among its own parts, a
    // repeated node and a skewed offset rotation are all refused.
    assert!(config(vec![doll.link("hero"), doll.link("hero")]).is_err());
    assert!(config(vec![doll.link("hero"), doll.link("villain")]).is_err());
    let own = doll.parts[0].id.clone();
    assert!(config(vec![doll.link(&own)]).is_err());
    let mut twice = doll.link("hero");
    twice.parts[1].node = twice.parts[0].node.clone();
    assert!(config(vec![twice]).is_err());
    let mut skewed = doll.link("hero");
    skewed.parts[2].node_rotation = [0., 0., 0., 2.];
    assert!(config(vec![skewed]).is_err());
    assert!(config(vec![Link { actor: "hero".into(), parts: vec![] }]).is_err());
    // A link survives the snapshot only when present.
    let json = serde_json::to_string(&PhysicsConfig::default()).unwrap();
    assert!(!json.contains("ragdolls"));
}

/// The skeleton as a rig with both arms hanging 1.2 rad below the ragdoll's
/// T-pose, bound to the fixture's model so the simulation can evaluate it.
fn bind_rig(p: &mut crate::Project) -> crate::visual::evaluator::Rig {
    use crate::visual::evaluator::{Local, Node, Rig};
    use glam::{Quat, Vec3};
    let bones = skeleton();
    let model = |b: &Bone| (Vec3::from_array(b.translation), Quat::from_array(b.rotation));
    let nodes = bones
        .iter()
        .map(|b| {
            let (t, mut q) = model(b);
            if b.name.ends_with("LeftArm") || b.name.ends_with("RightArm") {
                let down = if b.name.ends_with("LeftArm") { -1.2 } else { 1.2 };
                q = Quat::from_rotation_z(down) * q;
            }
            let (t, q) = match b.parent {
                Some(i) => {
                    let (pt, pq) = model(&bones[i]);
                    (pq.inverse() * (t - pt), pq.inverse() * q)
                }
                None => (t, q),
            };
            let rest = Local { translation: t.to_array(), rotation: q.normalize().to_array(), ..Default::default() };
            Node { name: b.name.clone(), parent: b.parent, rest, matrix: None }
        })
        .collect();
    let rig = Rig { nodes, ..Default::default() };
    let asset = p.assets.get_mut("rig").unwrap();
    let mesh = blake3::hash(b"doll").to_hex();
    let binding = crate::visual::bones::asset::encode(asset, mesh.as_str(), &rig, &[], None).unwrap();
    asset.settings[crate::visual::bones::asset::FIELD] = binding;
    rig
}

#[test]
fn ragdolls_and_hit_regions_share_one_copy_of_a_bound_model() {
    use crate::physics::animated::{Catalog, prepare};
    let (mut p, _) = linked_project();
    bind_rig(&mut p);
    let mut second = p.game.play.as_ref().unwrap().physics.ragdolls[0].clone();
    second.actor = "actor2".into();
    p.game.play.as_mut().unwrap().physics.ragdolls.push(second);
    let actor = p.scene.entities.iter_mut().find(|e| e.id == "actor").unwrap();
    actor.components.visual.as_mut().unwrap().clip = None;
    let mut entity = actor.clone();
    entity.id = "actor2".into();
    p.scene.entities.push(entity);
    let cast = crate::arcade::Cast::new(p.uses_scene_graph(), &p.scene.entities);
    let mut bound = Default::default();
    let models = prepare(&p, &p, &cast, &mut bound).unwrap();
    assert_eq!((models.len(), bound.len()), (2, 1));
    assert_eq!(std::sync::Arc::strong_count(&bound["rig"]), 3);
    let _catalog = Catalog::prepare(&p, &p, &cast, bound.clone()).unwrap();
    // Its own cache, the clone above and at least one posed actor.
    assert!(std::sync::Arc::strong_count(&bound["rig"]) > 4);
}

/// Walks along +X at 1.2 m/s, 0.3 m up so no foot starts in the ground,
/// turned to face the walk, and falls on tick 20.
const WALKING: &str = r#"function step(f){
    const animation={graph:{id:"hero"}}
    if(f.tick>=20) animation.ragdoll={active:true}
    const actor={animation}
    if(f.tick<=20) actor.translation=[1+0.02*f.tick,0.3,2]
    return {actors:{actor}}
} return {step}"#;

#[test]
fn a_bound_character_starts_its_ragdoll_on_the_animated_bones() {
    use crate::visual::evaluator::{Playback, Pose};
    use glam::{Mat4, Quat, Vec3};
    let (mut p, doll) = linked_project();
    let rig = bind_rig(&mut p);
    let turned = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let mut scene = serde_json::to_value(&p.scene).unwrap();
    for e in scene["entities"].as_array_mut().unwrap() {
        if e["id"] == "actor" {
            e["components"]["Transform"]["rotation"] = serde_json::json!(turned.to_array());
            e["components"]["Visual"].as_object_mut().unwrap().remove("clip");
        }
    }
    p.scene = serde_json::from_value(scene).unwrap();
    let mut run = crate::visual::graph::tests::start(&mut p, WALKING, 400);
    run.advance(20).unwrap();
    let f = run.state.play.as_ref().unwrap().clone();

    // Where the bound model shows each linked node on tick 20.
    let at = Mat4::from_rotation_translation(turned, Vec3::new(1.4, 0.3, 2.));
    let mut pose = Pose::default();
    rig.controlled(&[], Playback { clip: None, seconds: 0., speed: 1., looping: true, animation: None, model: at }, &mut pose);
    let shown = |node: &str| {
        let (_, q, t) = (at * pose.world[rig.node_index(node).unwrap()]).to_scale_rotation_translation();
        (t, q)
    };
    // One physics tick after the switch, every bone is within the 2 cm the
    // walk carries it, and turned as the animation turned it.
    for (bone, (t, q), velocity, _) in doll.pose(&f.physics).unwrap() {
        let (want_t, want_q) = shown(&skeleton()[bone].name);
        let off = (Vec3::from_array(t) - want_t).length();
        assert!(off < 0.03, "{} is {off} m from its animated place", skeleton()[bone].name);
        assert!(Quat::from_array(q).dot(want_q).abs() > 0.999, "{} turned away by {} at {t:?}", skeleton()[bone].name, Quat::from_array(q).angle_between(want_q));
        assert!((velocity[0] - 1.2).abs() < 0.05 && velocity[2].abs() < 0.05, "{} moves at {velocity:?}", skeleton()[bone].name);
    }
    // The arms hang, as the rig shows them, not out in the T-pose.
    let forearm = doll.parts.iter().position(|part| part.name.ends_with("LeftForeArm")).unwrap();
    let (_, (hand_at, _), _, _) = doll.pose(&f.physics).unwrap()[forearm];
    assert!(hand_at[1] < 1.5, "the left forearm is {} m up", hand_at[1]);

    // The switch replays bit for bit after a seek.
    run.advance(40).unwrap();
    let digest = run.state.digest();
    run.seek(10).unwrap();
    run.advance(50).unwrap();
    assert_eq!(run.state.digest(), digest);

    // A linked node the bound rig lacks stops the run on its first tick,
    // naming the actor and the node.
    let mut play = serde_json::to_value(p.game.play.as_ref().unwrap()).unwrap();
    play["physics"]["ragdolls"][0]["parts"][3]["node"] = serde_json::json!("nowhere");
    p.game.play = Some(serde_json::from_value(play).unwrap());
    let mut run = crate::visual::graph::tests::start(&mut p, WALKING, 400);
    let error = run.advance(1).unwrap_err();
    assert!(error.contains("ragdolls.actor") && error.contains("no node nowhere"), "{error}");
}
