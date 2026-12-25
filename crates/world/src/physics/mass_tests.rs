use super::*;

fn part() -> Body {
    Body {
        mass: 4.,
        inertia: Some([2., 3., 4.]),
        velocity: [1., 2., -1.],
        angular_velocity: [0.5, -2., 3.],
        ..body(cube(1., 1., 1.))
    }
}
fn edit(keep: Keep) -> BodyAction {
    BodyAction::MassProperties(MassProperties {
        mass: Some(3.),
        inertia: Some([1., 1.5, 2.]),
        center_of_mass: Some([0.15, -0.3, 0.55]),
        keep,
        ..Default::default()
    })
}
fn moment(w: &Physics) -> (V, V) {
    let pose = w.pose("part").unwrap();
    let def = w.body("part").unwrap();
    let p = vec(pose.velocity) * f64::from(def.mass);
    let spin = motion::transform_tensor(
        quat(pose.rotation),
        motion::inertia(def),
        vec(pose.angular_velocity),
    );
    (p, spin + vec(w.center_of_mass("part").unwrap()).cross(p))
}
fn velocity(w: &Physics, point: V) -> V {
    let pose = w.pose("part").unwrap();
    vec(pose.velocity)
        + vec(pose.angular_velocity).cross(point - vec(w.center_of_mass("part").unwrap()))
}

#[test]
fn separation_preserves_rigid_velocity_and_queued_world_wrench() {
    let mut w = free();
    w.insert("part", &part(), [3., 4., 1.], q_y(1.32)).unwrap();
    let sample = dvec3(1., 5., 2.);
    let v = velocity(&w, sample);
    let pose = w.pose("part").unwrap().clone();
    let mut other = w.clone();
    let at = BodyAction::ForceAt {
        point: arr(sample),
        force: [1., 20., 3.],
    };
    w.apply("part", at.clone()).unwrap();
    w.apply("part", edit(Keep::Velocity)).unwrap();
    other.apply("part", edit(Keep::Velocity)).unwrap();
    other.apply("part", at).unwrap();
    let next = w.pose("part").unwrap();
    assert_eq!(next.translation, pose.translation);
    assert_eq!(next.rotation, pose.rotation);
    assert_eq!(next.angular_velocity, pose.angular_velocity);
    assert!((v - velocity(&w, sample)).length() < 3e-6);
    assert!((vec(w.0.bodies["part"].torque) - vec(other.0.bodies["part"].torque)).length() < 1e-5);
}

#[test]
fn conserve_momenta_about_a_fixed_origin_and_restore() {
    let mut w = free();
    w.insert("part", &part(), [3., 4., 1.], q_y(-0.9)).unwrap();
    let (p, l) = moment(&w);
    w.apply("part", edit(Keep::Momentum)).unwrap();
    let (p1, l1) = moment(&w);
    assert!((p1 - p).length() < 2e-6);
    assert!((l1 - l).length() < 5e-6, "{l1:?} / {l:?}");
    let mut restored: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    for _ in 0..64 {
        w.step(&void(), 0.).unwrap();
        restored.step(&void(), 0.).unwrap();
    }
    assert_eq!(crate::fingerprint(&w), crate::fingerprint(&restored));
}
#[test]
fn rejection_preserves_queued_state_and_validates_the_plane() {
    let mut w = free();
    put(&mut w, "part", part(), [0.; 3]);
    put(&mut w, "wall", solid(sphere(1.)), [20., 0., 0.]);
    w.apply("part", BodyAction::Force([7., 4., 9.])).unwrap();
    let before = crate::fingerprint(&w);
    for patch in [
        MassProperties::default(),
        MassProperties {
            mass: Some(-1.),
            ..Default::default()
        },
        MassProperties {
            mass: Some(f32::NAN),
            ..Default::default()
        },
        MassProperties {
            mass: Some(0.001),
            keep: Keep::Momentum,
            inertia: Some([1e-8; 3]),
            ..Default::default()
        },
        MassProperties {
            inertia: Some([0., 1., 1.]),
            ..Default::default()
        },
        MassProperties {
            inertia: Some([3., 1., 1.]),
            ..Default::default()
        },
        MassProperties {
            inertia: Some([3.; 3]),
            auto_inertia: true,
            ..Default::default()
        },
        MassProperties {
            center_of_mass: Some([0., f32::INFINITY, 0.]),
            ..Default::default()
        },
    ] {
        assert!(w.apply("part", BodyAction::MassProperties(patch)).is_err());
        assert_eq!(before, crate::fingerprint(&w));
    }
    assert!(w.apply("wall", edit(Keep::Velocity)).is_err());
    let mut plane = Physics::new(PhysicsConfig {
        plane: Some(Plane::Xy),
        gravity: [0.; 3],
        ..Default::default()
    })
    .unwrap();
    put(&mut plane, "part", body(sphere(1.)), [0., 0., 7.]);
    assert!(plane.apply("part", edit(Keep::Velocity)).is_err());
    plane
        .apply(
            "part",
            BodyAction::MassProperties(MassProperties {
                inertia: Some([2., 2., 4.]),
                center_of_mass: Some([1., 0., 0.]),
                ..Default::default()
            }),
        )
        .unwrap();
    plane
        .apply(
            "part",
            BodyAction::ImpulseAt {
                point: [0., 0., 12.],
                impulse: [0., 4., 0.],
            },
        )
        .unwrap();
    assert_eq!(plane.pose("part").unwrap().angular_velocity, [0., 0., -1.]);
    plane.step(&void(), 0.).unwrap();
    assert_eq!(plane.pose("part").unwrap().translation[2], 7.);
}

#[test]
fn orbit_about_center_and_cast_use_the_same_pivot() {
    let mut w = free();
    put(
        &mut w,
        "part",
        Body {
            center_of_mass: [1., 0., 0.],
            angular_velocity: [0., 0., 1.],
            ..body(sphere(0.1))
        },
        [0.; 3],
    );
    for _ in 0..60 {
        w.step(&void(), 0.).unwrap();
    }
    let expected = V::X - Q::from_rotation_z(1.) * V::X;
    assert!((vec(w.pose("part").unwrap().translation) - expected).length() < 3e-5);
    let hit = vec(w.center_of_mass("part").unwrap());
    assert!((hit - V::X).length() < 3e-5);
    for plane in [None, Some(Plane::Xy)] {
        let mut w = Physics::new(PhysicsConfig {
            plane,
            gravity: [0.; 3],
            substeps: 1,
            ..Default::default()
        })
        .unwrap();
        put(
            &mut w,
            "part",
            Body {
                center_of_mass: [1., 0., 0.],
                angular_velocity: [0., 0., std::f32::consts::PI * 60.],
                ccd: true,
                ..body(sphere(0.1))
            },
            [0.; 3],
        );
        put(
            &mut w,
            "marker",
            Body {
                sensor: true,
                ..solid(sphere(0.1))
            },
            [1., -1., 0.],
        );
        w.step(&void(), 0.).unwrap();
        assert!(w.events().iter().any(|h| h.sensor), "{plane:?}");
    }
}
#[test]
fn script_atomic_mass_fields_rollback_and_seek() {
    let mut run = scripted_run(
        r#"function step(f){
      const b=f.actors.ball
      const change=f.tick===1?{mass:900}:f.tick===2?{inertia:[600,650,630]}:
          f.tick===3?{massProperties:{mass:800,centerOfMass:[0.1,0,0],keep:'momentum'}}:
          f.tick===12?{mass:700,massProperties:{mass:500}}:{}
      return {actors:{ball:change},state:{mass:b.mass,i:b.inertia,c:b.centerOfMass}}
    } return {step}"#,
    );
    run.advance(4).unwrap();
    let state = &run.state.play.as_ref().unwrap().state;
    assert_eq!(state["mass"], 800.);
    assert_eq!(state["i"][0], 600.);
    near(state["c"][0].as_f64().unwrap() as f32, 0.1, 1e-6);
    run.advance(7).unwrap();
    let saved = run.recording();
    let digest = run.state.digest();
    assert!(run.step().unwrap_err().contains("conflicting mass"));
    assert_eq!(run.recording(), saved);
    run.seek(1).unwrap();
    run.advance(10).unwrap();
    assert_eq!(run.state.digest(), digest);
}

/// A splinter in a blast ends up at the fastest that the world allows. It must
/// not end the tick for everything else.
#[test]
fn what_an_impulse_throws_too_fast_goes_on_at_the_limit() {
    let t = Terrain::default();
    let mut p = Physics::default();
    let splinter = Body { mass: 0.01, ..body(cube(0.02, 0.01, 0.03)) };
    for (id, x) in [("spun", 0.), ("thrown", 40.), ("both", 80.)] {
        put(&mut p, id, splinter.clone(), [x, 5., 0.]);
    }
    p.apply("spun", BodyAction::AngularImpulse([3., -1., 0.])).unwrap();
    p.apply("thrown", BodyAction::Impulse([0., 900., 0.])).unwrap();
    let spun = p.pose("spun").unwrap().angular_velocity;
    assert_eq!(spun.iter().fold(0f32, |m, v| m.max(v.abs())), MAX_SPIN);
    // It keeps its direction as far as the moments of the body let it.
    assert!(spun[0] > 0. && spun[1] < 0. && spun[2] == 0.);
    assert_eq!(p.pose("thrown").unwrap().velocity, [0., MAX_SPEED, 0.]);
    // A force that acts through the tick reaches the solver instead.
    p.apply("both", BodyAction::Force([0., 0., 90_000.])).unwrap();
    p.apply("both", BodyAction::Torque([0., 9_000., 0.])).unwrap();
    for _ in 0..3 {
        p.step(&t, 0.).unwrap();
        for id in ["spun", "thrown", "both"] {
            let pose = p.pose(id).unwrap();
            assert!(bounded(pose.velocity, MAX_SPEED) && bounded(pose.angular_velocity, MAX_SPIN), "{id}: {pose:?}");
        }
    }
    // What is no number at all is still refused.
    assert!(p.apply("spun", BodyAction::AngularImpulse([f32::NAN, 0., 0.])).is_err());
    assert!(p.apply("spun", BodyAction::AngularVelocity([MAX_SPIN * 2., 0., 0.])).is_err());
}
