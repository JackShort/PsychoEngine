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
