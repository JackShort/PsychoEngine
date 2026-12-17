//! Independent checks use the normal/parallel decomposition of a moment,
//! not the solver's tensor helper. These tests exercise arbitrary geometry.
use super::*;

fn as_array(q: Q) -> [f32; 4] {
    q.to_array().map(|x| x as f32)
}

fn axis_body() -> Body {
    Body {
        mass: 2.,
        inertia: Some([2., 4., 5.]),
        inertia_orientation: Some(as_array(Q::from_rotation_z(std::f64::consts::FRAC_PI_4))),
        ..body(sphere(0.08))
    }
}

// World linear and angular momentum about zero, and total kinetic energy.
fn quantities(w: &Physics, id: &str) -> (V, V, f64) {
    let b = w.body(id).unwrap();
    let p = w.pose(id).unwrap();
    let v = vec(p.velocity);
    let spin = vec(p.angular_velocity);
    let linear = v * f64::from(b.mass);
    let r = quat(p.rotation);
    let center = vec(p.translation) + r * vec(b.center_of_mass);
    let frame = r * quat(b.inertia_orientation.unwrap_or(IDENTITY));
    let values = b.inertia.unwrap();
    let mut angular = V::ZERO;
    for (axis, i) in [V::X, V::Y, V::Z].into_iter().zip(values) {
        let world = frame * axis;
        angular += world * (world.dot(spin) * f64::from(i));
    }
    let energy = (linear.dot(v) + angular.dot(spin)) * 0.5;
    (linear, center.cross(linear) + angular, energy)
}

#[test]
fn rotated_impulses_change_spin_without_rotating_collision_or_pose() {
    let mut w = free();
    let mut b = axis_body();
    b.shape = cube(0.4, 0.1, 0.25);
    b.center_of_mass = [0.25, 0., 0.];
    let orient = q_y(std::f64::consts::FRAC_PI_2);
    let r = quat(orient);
    w.insert("sample", &b, [2., 0., 0.], orient).unwrap();
    let before = w.pose("sample").unwrap().clone();
    let hit = w.query(&void(), &ray([2., 1., 0.], [0., -1., 0.])).unwrap();
    near(hit[0].point[1], 0.1, 1e-6);
    let center = vec(w.center_of_mass("sample").unwrap());
    let rotated = r * V::Z;
    w.apply(
        "sample",
        BodyAction::ImpulseAt {
            point: arr(center + r * V::Y),
            impulse: arr(rotated * 8.),
        },
    )
    .unwrap();
    let p = w.pose("sample").unwrap();
    // Local J = [[3,-1,0],[-1,3,0],[0,0,5]]. A torque of
    // (8,0,0) therefore produces (3,1,0), with coupled axes.
    assert!((vec(p.angular_velocity) - r * dvec3(3., 1., 0.)).length() < 2e-6);
    assert!((vec(p.velocity) - rotated * 4.).length() < 1e-6);
    assert_eq!(p.translation, before.translation);
    assert_eq!(p.rotation, before.rotation);
    assert_eq!(w.principal_inertia("sample").unwrap(), [2., 4., 5.]);
    assert_eq!(w.axis_inertia("sample").unwrap(), [3., 3., 5.]);
}

#[test]
fn arbitrary_shift_conserves_total_momenta_and_preserves_unforced_motion() {
    for principal in [[2., 4., 5.], [2., 4., 4.], [4., 2., 4.], [4., 4., 2.]] {
        let mut w = free();
        let b = Body {
            inertia: Some(principal),
            center_of_mass: [0.3, -0.1, 0.2],
            angular_velocity: [0.51, -1.23, 0.67],
            velocity: [-0.8, 0.9, 1.04],
            ..axis_body()
        };
        w.insert("sample", &b, [1., -0.4, 0.3], q_y(0.63)).unwrap();
        let (p, l, _) = quantities(&w, "sample");
        let pose = w.pose("sample").unwrap().clone();
        let other = Q::from_axis_angle(dvec3(-1.2, 3.4, 0.6).normalize(), 1.2);
        w.apply(
            "sample",
            BodyAction::MassProperties(MassProperties {
                mass: Some(2.5),
                inertia: Some(principal),
                inertia_orientation: Some(as_array(other)),
                center_of_mass: Some([-0.1, 0.2, 0.4]),
                keep: Keep::Momentum,
                ..Default::default()
            }),
        )
        .unwrap();
        let (p1, l1, e1) = quantities(&w, "sample");
        assert!((p1 - p).length() < 2e-6 && (l1 - l).length() < 4e-6);
        let changed = w.pose("sample").unwrap();
        assert_eq!(changed.translation, pose.translation);
        assert_eq!(changed.rotation, pose.rotation);
        let mut replay: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
        assert_eq!(crate::fingerprint(&w), crate::fingerprint(&replay));
        run(&mut w, &void(), 120);
        run(&mut replay, &void(), 120);
        let (p2, l2, e2) = quantities(&w, "sample");
        assert!((p2 - p1).length() < 2e-5);
        assert!((l2 - l1).length() < 5e-4, "{principal:?}: {l2:?} vs {l1:?}");
        assert!((e2 - e1).abs() < 4e-4, "{principal:?}: {e2} vs {e1}");
        assert_eq!(crate::fingerprint(&w), crate::fingerprint(&replay));
    }
}

#[test]
fn splitting_a_rigid_pair_preserves_momenta_and_kinetic_energy() {
    // Two isotropic masses 4 and 1 at local positions zero and (3,4,0).
    // Principal directions are along their separation and transverse to it.
    let r = quat(q_y(0.671)) * Q::from_rotation_x(-0.4);
    let origin = dvec3(1., -1., 3.);
    let omega = dvec3(0.25, -0.58, 1.14);
    let v = dvec3(4., -7., 3.);
    let d = dvec3(3., 4., 0.);
    let mut w = free();
    let combined = Body {
        mass: 5.,
        center_of_mass: [0.6, 0.8, 0.],
        inertia: Some([3., 23., 23.]),
        inertia_orientation: Some([0., 0., 0.4472136, 0.8944272]),
        velocity: arr(v),
        angular_velocity: arr(omega),
        ..body(sphere(0.2))
    };
    w.insert("a", &combined, arr(origin), as_array(r)).unwrap();
    let (p, l, e) = quantities(&w, "a");
    w.apply(
        "a",
        BodyAction::MassProperties(MassProperties {
            mass: Some(4.),
            center_of_mass: Some([0.; 3]),
            inertia: Some([2.; 3]),
            ..Default::default()
        }),
    )
    .unwrap();
    let other = Body {
        mass: 1.,
        inertia: Some([1.; 3]),
        velocity: arr(v + omega.cross(r * (d * 0.8))),
        angular_velocity: arr(omega),
        ..body(sphere(0.2))
    };
    w.insert("b", &other, arr(origin + r * d), as_array(r))
        .unwrap();
    let (pa, la, ea) = quantities(&w, "a");
    let (pb, lb, eb) = quantities(&w, "b");
    assert!((pa + pb - p).length() < 2e-6);
    assert!((la + lb - l).length() < 1e-5);
    assert!((ea + eb - e).abs() < 1e-5);
}

#[test]
fn normal_projection_uses_full_tensor_in_planar_motion() {
    let mut w = Physics::new(PhysicsConfig {
        plane: Some(Plane::Xz),
        gravity: [0.; 3],
        ..Default::default()
    })
    .unwrap();
    put(&mut w, "sample", axis_body(), [0., 2., 0.]);
    w.apply("sample", BodyAction::AngularImpulse([0., 6., 0.]))
        .unwrap();
    assert_eq!(w.pose("sample").unwrap().angular_velocity, [0., 2., 0.]);
    assert_eq!(w.principal_inertia("sample").unwrap(), [2., 4., 5.]);
    assert_eq!(w.axis_inertia("sample").unwrap(), [3., 3., 5.]);
    w.apply(
        "sample",
        BodyAction::MassProperties(MassProperties {
            inertia: Some([2., 4., 5.]),
            keep: Keep::Momentum,
            ..Default::default()
        }),
    )
    .unwrap();
    run(&mut w, &void(), 5);
    assert_eq!(w.pose("sample").unwrap().angular_velocity, [0., 1.5, 0.]);
}

#[test]
fn inertial_frames_are_atomic_unique_and_backward_compatible() {
    let mut w = free();
    let basis = axis_body().inertia_orientation.unwrap();
    let old = serde_json::to_value(body(sphere(0.4))).unwrap();
    assert!(old.get("inertiaOrientation").is_none());
    let back: Body = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(back).unwrap(), old);
    assert!(
        Body {
            inertia_orientation: Some(basis),
            ..body(sphere(0.4))
        }
        .validate()
        .is_err()
    );
    let mut opposite = free();
    put(
        &mut opposite,
        "sample",
        Body {
            inertia_orientation: Some(basis.map(|x| -x)),
            ..axis_body()
        },
        [0.; 3],
    );
    put(&mut w, "sample", axis_body(), [0.; 3]);
    assert_eq!(crate::fingerprint(&w), crate::fingerprint(&opposite));
    w.apply("sample", BodyAction::Torque([1., -1., 0.]))
        .unwrap();
    let digest = crate::fingerprint(&w);
    for edit in [
        MassProperties {
            inertia_orientation: Some([0.; 4]),
            inertia: Some([2.; 3]),
            ..Default::default()
        },
        MassProperties {
            inertia_orientation: Some([0., 0., 0., 2.]),
            inertia: Some([1.; 3]),
            ..Default::default()
        },
        MassProperties {
            inertia_orientation: Some([0., 0., f32::NAN, 0.]),
            inertia: Some([1.; 3]),
            ..Default::default()
        },
        MassProperties {
            inertia_orientation: Some(basis),
            auto_inertia: true,
            ..Default::default()
        },
        MassProperties {
            inertia_orientation: Some(basis),
            mass: Some(1.),
            ..Default::default()
        },
    ] {
        assert!(w.apply("sample", BodyAction::MassProperties(edit)).is_err());
        assert_eq!(digest, crate::fingerprint(&w));
    }
    w.apply(
        "sample",
        BodyAction::MassProperties(MassProperties {
            mass: Some(1.),
            ..Default::default()
        }),
    )
    .unwrap();
    assert!(w.body("sample").unwrap().inertia_orientation.is_some());
    w.apply(
        "sample",
        BodyAction::MassProperties(MassProperties {
            auto_inertia: true,
            ..Default::default()
        }),
    )
    .unwrap();
    assert!(w.body("sample").unwrap().inertia_orientation.is_none());
    let mut ordinary = free();
    let mut explicit = free();
    put(
        &mut ordinary,
        "sample",
        Body {
            inertia_orientation: None,
            ..axis_body()
        },
        [0.; 3],
    );
    put(
        &mut explicit,
        "sample",
        Body {
            inertia_orientation: Some(IDENTITY),
            ..axis_body()
        },
        [0.; 3],
    );
    assert_eq!(crate::fingerprint(&ordinary), crate::fingerprint(&explicit));
    assert!(
        serde_json::to_value(explicit.body("sample").unwrap())
            .unwrap()
            .get("inertiaOrientation")
            .is_none()
    );
}

#[test]
fn free_and_contact_motion_agree_with_rotated_principal_body() {
    // The sphere has no preferred collision orientation. Moving the
    // inertial rotation into its body transform must yield the same
    // physical response, including off-centre frictional impulses.
    let mut oblique = free();
    let mut aligned = free();
    let orientation = axis_body().inertia_orientation.unwrap();
    for (w, frame) in [(&mut oblique, Some(orientation)), (&mut aligned, None)] {
        let b = Body {
            shape: sphere(0.4),
            inertia_orientation: frame,
            velocity: [-0.4, -2., 3.],
            angular_velocity: [0.2, -1., 0.15],
            restitution: 0.7,
            ..axis_body()
        };
        w.insert(
            "sample",
            &b,
            [0., 0.5, 0.],
            if frame.is_some() {
                IDENTITY
            } else {
                orientation
            },
        )
        .unwrap();
        put(w, "floor", solid(cube(5., 0.2, 5.)), [0., -0.2, 0.]);
        w.apply("sample", BodyAction::Torque([1.75, 2.25, -4.]))
            .unwrap();
        run(w, &void(), 14);
    }
    let a = oblique.pose("sample").unwrap();
    let b = aligned.pose("sample").unwrap();
    assert!(a.velocity[1] > 0.);
    assert!((vec(a.velocity) - vec(b.velocity)).length() < 1e-5);
    assert!((vec(a.angular_velocity) - vec(b.angular_velocity)).length() < 2e-5);
    assert!((vec(a.translation) - vec(b.translation)).length() < 1e-5);
    assert!(
        1. - (quat(a.rotation) * quat(orientation))
            .dot(quat(b.rotation))
            .abs()
            < 1e-9
    );
}
