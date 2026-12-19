//! Cylinders and cones as bodies, compound parts, query shapes and the
//! character controller, through the public world interface.
use super::super::*;
use crate::Landform;
use std::f64::consts::PI;

fn cylinder(radius: f32, half_height: f32) -> Shape {
    Shape::Cylinder {
        radius,
        half_height,
        center: [0.; 3],
        axis: [0., 1., 0.],
    }
}
fn cone(radius: f32, half_height: f32) -> Shape {
    Shape::Cone {
        radius,
        half_height,
        center: [0.; 3],
        axis: [0., 1., 0.],
    }
}
fn cube(x: f32, y: f32, z: f32) -> Shape {
    Shape::Box {
        half_extents: [x, y, z],
    }
}
fn dynamic(shape: Shape) -> Body {
    Body {
        shape,
        ..Default::default()
    }
}
fn fixed(shape: Shape) -> Body {
    Body {
        kind: BodyKind::Static,
        ..dynamic(shape)
    }
}
fn void() -> Terrain {
    Terrain {
        form: Landform::Void,
        ..Default::default()
    }
}
fn free() -> Physics {
    Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        ..Default::default()
    })
    .unwrap()
}
fn put(w: &mut Physics, id: &str, b: Body, p: [f32; 3]) {
    w.insert(id, &b, p, IDENTITY).unwrap();
}
fn run(w: &mut Physics, t: &Terrain, steps: usize) {
    for i in 0..steps {
        w.step(t, 0.).unwrap_or_else(|e| panic!("tick {i}: {e}"));
        w.validate().unwrap();
    }
}
fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} != {b} (tolerance {tolerance})");
}
fn close(a: [f32; 3], b: [f64; 3], tolerance: f64) {
    for i in 0..3 {
        assert!((f64::from(a[i]) - b[i]).abs() <= tolerance, "{a:?} != {b:?}");
    }
}
fn query(w: &Physics, q: PhysicsQuery) -> Vec<Hit> {
    w.query(&void(), &q).unwrap()
}
fn overlap(w: &Physics, shape: Shape, p: [f32; 3]) -> Vec<Hit> {
    query(
        w,
        PhysicsQuery::Overlap {
            shape,
            translation: p,
            rotation: IDENTITY,
            filter: Default::default(),
        },
    )
}
fn sweep(w: &Physics, shape: Shape, p: [f32; 3], d: [f32; 3]) -> Vec<Hit> {
    query(
        w,
        PhysicsQuery::Sweep {
            shape,
            translation: p,
            rotation: IDENTITY,
            displacement: d,
            filter: Default::default(),
        },
    )
}

#[test]
fn mass_properties_match_closed_forms() {
    // A cylinder of radius 0.5 and height 2 about its centre.
    let can = Body {
        mass: 6.,
        ..dynamic(cylinder(0.5, 1.))
    };
    close(can.principal_inertia(), [2.375, 0.75, 2.375], 1e-6);
    let info = can.shape.convex_properties(6., [0.; 3]).unwrap();
    near(info.volume, PI * 0.5, 1e-12);
    assert_eq!(info.centroid, [0.; 3]);
    assert_eq!((info.faces, info.edges), (0, 0));
    // A cone of radius 0.6 and height 1.8. Its centroid is a quarter of
    // the height above the base, so half the half height below the origin.
    let spike = cone(0.6, 0.9);
    let info = spike.convex_properties(5., [0.; 3]).unwrap();
    near(info.volume, PI * 0.36 * 1.8 / 3., 1e-6);
    near(info.centroid[1], -0.45, 1e-7);
    let across = 3. / 80. * 5. * (4. * 0.36 + 3.24);
    let along = 0.3 * 5. * 0.36;
    close(info.centered.inertia, [across, along, across], 1e-6);
    close(
        info.frame.inertia,
        [across + 5. * 0.2025, along, across + 5. * 0.2025],
        1e-6,
    );
    let mut w = free();
    put(
        &mut w,
        "spike",
        Body {
            mass: 5.,
            center_of_mass: [0., -0.45, 0.],
            ..dynamic(spike)
        },
        [0.; 3],
    );
    close(
        w.principal_inertia("spike").unwrap(),
        [across, along, across],
        1e-6,
    );
    // An axle along X, placed off the origin.
    let axle = Shape::Cylinder {
        radius: 0.4,
        half_height: 0.3,
        center: [0.5, 0., 0.],
        axis: [1., 0., 0.],
    };
    let info = axle.convex_properties(2., [0.; 3]).unwrap();
    close(arr(vec(info.centroid.map(|x| x as f32))), [0.5, 0., 0.], 1e-7);
    let spin = 2. * 0.16 / 2.;
    let tumble = 2. * (0.16 / 4. + 0.36 / 12.) + 2. * 0.25;
    near(info.frame.tensor[0][0], spin, 1e-7);
    near(info.frame.tensor[1][1], tumble, 1e-7);
    near(info.frame.tensor[2][2], tumble, 1e-7);
    near(info.frame.tensor[0][1].abs() + info.frame.tensor[1][2].abs(), 0., 1e-12);
    // An angular impulse about the axis spins up by the axial moment.
    put(
        &mut w,
        "axle",
        Body {
            mass: 2.,
            center_of_mass: [0.5, 0., 0.],
            ..dynamic(axle)
        },
        [4., 0., 0.],
    );
    w.apply("axle", BodyAction::AngularImpulse([0.32, 0., 0.]))
        .unwrap();
    close(w.pose("axle").unwrap().angular_velocity, [2., 0., 0.], 1e-5);
}

#[test]
fn invalid_shapes_and_planar_worlds_are_rejected_without_mutation() {
    let bad = [
        cylinder(0., 1.),
        cylinder(1., 0.0001),
        cylinder(f32::NAN, 1.),
        cone(1001., 1.),
        cone(1., f32::INFINITY),
        Shape::Cylinder {
            radius: 1.,
            half_height: 1.,
            center: [0.; 3],
            axis: [0., 2., 0.],
        },
        Shape::Cone {
            radius: 1.,
            half_height: 1.,
            center: [0.; 3],
            axis: [0.; 3],
        },
        Shape::Cylinder {
            radius: 1.,
            half_height: 1.,
            center: [0., 1001., 0.],
            axis: [0., 1., 0.],
        },
    ];
    let mut w = free();
    for (i, shape) in bad.into_iter().enumerate() {
        assert!(shape.validate().is_err(), "case {i}");
        assert!(w.insert("bad", &dynamic(shape.clone()), [0.; 3], IDENTITY).is_err());
        assert!(
            w.query(
                &void(),
                &PhysicsQuery::Overlap {
                    shape,
                    translation: [0.; 3],
                    rotation: IDENTITY,
                    filter: Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(w, free());
    }
    let mut flat = Physics::new(PhysicsConfig {
        plane: Some(Plane::Xy),
        ..Default::default()
    })
    .unwrap();
    for shape in [cylinder(0.5, 0.5), cone(0.5, 0.5)] {
        assert!(flat.insert("solid", &dynamic(shape), [0.; 3], IDENTITY).is_err());
    }
    assert!(flat.is_empty());
}

#[test]
fn defaults_stay_out_of_json_and_worlds_round_trip() {
    let plain = serde_json::to_value(cylinder(0.5, 1.)).unwrap();
    assert_eq!(
        plain,
        serde_json::json!({"type": "cylinder", "radius": 0.5, "halfHeight": 1.0})
    );
    let read: Shape =
        serde_json::from_str(r#"{"type":"cone","radius":0.25,"halfHeight":0.5}"#).unwrap();
    assert_eq!(read, cone(0.25, 0.5));
    let wheel = Shape::Cylinder {
        radius: 0.4,
        half_height: 0.1,
        center: [0.5, 0., 0.],
        axis: [1., 0., 0.],
    };
    let text = serde_json::to_string(&wheel).unwrap();
    assert!(text.contains("\"center\"") && text.contains("\"axis\""), "{text}");
    assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), wheel);
    assert!(serde_json::from_str::<Shape>(r#"{"type":"cone","radius":1,"halfHeight":1,"top":2}"#).is_err());
    // A world with both shapes in motion restores to the same state and
    // then steps to the same state.
    let mut w = Physics::default();
    put(&mut w, "can", dynamic(cylinder(0.3, 0.4)), [0., 1., 0.]);
    put(&mut w, "spike", dynamic(cone(0.4, 0.3)), [0.2, 2.2, 0.1]);
    put(&mut w, "wheel", dynamic(wheel), [2., 1., 0.]);
    let t = Terrain::default();
    run(&mut w, &t, 40);
    let mut restored: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    assert_eq!(restored, w);
    run(&mut w, &t, 40);
    run(&mut restored, &t, 40);
    assert_eq!(restored, w);
    assert_eq!(
        serde_json::to_vec(&restored).unwrap(),
        serde_json::to_vec(&w).unwrap()
    );
}

#[test]
fn solids_rest_on_ground_boxes_meshes_and_each_other() {
    let slab = Shape::Mesh {
        vertices: vec![[-3., 0., -3.], [3., 0., -3.], [3., 0., 3.], [-3., 0., 3.]],
        triangles: vec![[0, 2, 1], [0, 3, 2]],
    };
    for support in 0..3 {
        let mut w = Physics::default();
        let terrain = match support {
            0 => Terrain::default(),
            1 => {
                put(&mut w, "floor", fixed(cube(3., 0.5, 3.)), [0., -0.5, 0.]);
                void()
            }
            _ => {
                put(&mut w, "floor", fixed(slab.clone()), [0.; 3]);
                void()
            }
        };
        put(&mut w, "can", dynamic(cylinder(0.3, 0.5)), [-1., 0.6, 0.]);
        put(&mut w, "spike", dynamic(cone(0.4, 0.3)), [1., 0.4, 0.]);
        // A stack of three, the top one a cone standing on its base.
        put(&mut w, "low", dynamic(cylinder(0.4, 0.2)), [0., 0.21, 1.5]);
        put(&mut w, "mid", dynamic(cylinder(0.35, 0.2)), [0., 0.62, 1.5]);
        put(&mut w, "top", dynamic(cone(0.3, 0.2)), [0., 1.03, 1.5]);
        run(&mut w, &terrain, 300);
        for (id, x, y, z) in [
            ("can", -1., 0.5, 0.),
            ("spike", 1., 0.3, 0.),
            ("low", 0., 0.2, 1.5),
            ("mid", 0., 0.6, 1.5),
            ("top", 0., 1., 1.5),
        ] {
            let p = w.pose(id).unwrap();
            close(p.translation, [x, y, z], 0.006);
            assert!(p.rotation[3] > 0.99999, "support {support} {id}: {p:?}");
            assert!(p.sleeping, "support {support} {id}: {p:?}");
        }
        assert!(w.pose("can").unwrap().grounded);
        assert_eq!(w.pose("top").unwrap().support.as_deref(), Some("mid"));
    }
}

#[test]
fn a_cylinder_on_its_side_rolls_without_slipping() {
    let lying = Shape::Cylinder {
        radius: 0.4,
        half_height: 0.6,
        center: [0.; 3],
        axis: [1., 0., 0.],
    };
    let mut w = Physics::default();
    put(
        &mut w,
        "log",
        Body {
            velocity: [0., 0., 2.],
            friction: 0.9,
            can_sleep: false,
            ..dynamic(lying)
        },
        [0., 0.4, 0.],
    );
    let t = Terrain::default();
    run(&mut w, &t, 90);
    let p = w.pose("log").unwrap();
    // Sliding turns into rolling. A solid cylinder keeps two thirds of
    // its speed, and the contact point stops moving over the ground.
    near(p.translation[1].into(), 0.4, 0.004);
    near(p.velocity[2].into(), 4. / 3., 0.05);
    near(
        f64::from(p.velocity[2]) - 0.4 * f64::from(p.angular_velocity[0]),
        0.,
        0.03,
    );
    assert!(p.translation[2] > 1.5 && p.translation[0].abs() < 0.01, "{p:?}");
    assert!(p.angular_velocity[1].abs() < 0.02 && p.angular_velocity[2].abs() < 0.02);
    // A cone on its side rolls in a circle about its apex.
    let mut w = Physics::default();
    let tilt = Q::from_rotation_z((0.5f64 / 1.).atan() - PI / 2.);
    put(&mut w, "floor", fixed(cube(6., 0.5, 6.)), [0., -0.5, 0.]);
    w.insert(
        "spike",
        &Body {
            angular_velocity: arr(tilt * V::Y * 3.),
            friction: 0.9,
            can_sleep: false,
            ..dynamic(cone(0.5, 0.5))
        },
        [0., 0.6, 0.],
        tilt.to_array().map(|x| x as f32),
    )
    .unwrap();
    run(&mut w, &void(), 120);
    let p = w.pose("spike").unwrap();
    let axis = quat(p.rotation) * V::Y;
    let apex = vec(p.translation) + axis * 0.5;
    // The slant stays on the floor, so the apex stays at floor height and
    // the axis keeps its angle to the floor.
    near(apex.y, 0., 0.01);
    near(axis.y, -(0.5f64).atan().sin(), 0.01);
}

#[test]
fn queries_use_the_exact_solids() {
    let mut w = free();
    put(&mut w, "post", fixed(cylinder(0.5, 1.)), [0.; 3]);
    put(&mut w, "spike", fixed(cone(0.5, 1.)), [4., 0., 0.]);
    // A ball beside the corner of the bounding box misses the round side.
    let d = 0.5 + 0.2 + 0.01;
    let s = (d * std::f32::consts::FRAC_1_SQRT_2, d * std::f32::consts::FRAC_1_SQRT_2);
    assert!(overlap(&w, Shape::Sphere { radius: 0.2 }, [s.0, 0., s.1]).is_empty());
    let hit = &overlap(&w, Shape::Sphere { radius: 0.2 }, [s.0 - 0.02, 0., s.1 - 0.02])[0];
    assert_eq!(hit.id, "post");
    close(hit.normal, [0.5f64.sqrt(), 0., 0.5f64.sqrt()], 1e-5);
    near(hit.penetration.into(), 0.02 * 2f64.sqrt() - 0.01, 2e-5);
    // The cone narrows with height. At mid height its radius is 0.25.
    assert!(overlap(&w, Shape::Sphere { radius: 0.1 }, [4.4, 0.3, 0.]).is_empty());
    assert_eq!(overlap(&w, Shape::Sphere { radius: 0.1 }, [4.4, -0.6, 0.])[0].id, "spike");
    // A cylinder as the query shape, flat end first onto the post.
    let hit = &sweep(&w, cylinder(0.3, 0.2), [0.1, 3., 0.], [0., -4., 0.])[0];
    assert_eq!(hit.id, "post");
    near(hit.distance.into(), 1.8, 1e-4);
    close(hit.normal, [0., 1., 0.], 1e-6);
    // A box swept onto the apex stops on its point.
    let hit = &sweep(&w, cube(0.5, 0.1, 0.5), [4., 3., 0.], [0., -4., 0.])[0];
    assert_eq!(hit.id, "spike");
    near(hit.distance.into(), 1.9, 1e-4);
    close(hit.point, [4., 1., 0.], 1e-3);
    // A cone as the query shape meets the round side of the post apex
    // first when swept sideways with its axis along the motion.
    let dart = Shape::Cone {
        radius: 0.2,
        half_height: 0.3,
        center: [0.; 3],
        axis: [-1., 0., 0.],
    };
    let hit = &sweep(&w, dart, [3., 0.5, 0.], [-4., 0., 0.])[0];
    assert_eq!(hit.id, "post");
    near(hit.distance.into(), 3. - 0.3 - 0.5, 1e-4);
    close(hit.point, [0.5, 0.5, 0.], 1e-3);
    // Rays against both, and from inside.
    let ray = |origin, direction| {
        query(
            &w,
            PhysicsQuery::Ray {
                origin,
                direction,
                distance: 100.,
                filter: Default::default(),
            },
        )
    };
    let side = &ray([0.3, 0.25, -5.], [0., 0., 1.])[0];
    near(side.distance.into(), 5. - 0.4, 1e-5);
    close(side.normal, [0.6, 0., -0.8], 1e-5);
    let slant = &ray([4.25, 5., 0.], [0., -1., 0.])[0];
    near(slant.distance.into(), 5., 1e-5);
    close(slant.normal, [2. / 4.25f64.sqrt(), 0.5 / 4.25f64.sqrt(), 0.], 1e-5);
    assert_eq!(ray([0.1, 0.2, 0.1], [1., 0., 0.])[0].distance, 0.);
}

#[test]
fn compounds_take_cylinder_and_cone_parts() {
    // Two axles, so the cart stands on four separate lines of contact.
    let wheel = |x: f32, z: f32| Shape::Cylinder {
        radius: 0.4,
        half_height: 0.1,
        center: [x, -0.2, z],
        axis: [1., 0., 0.],
    };
    let hull = Shape::Convex {
        vertices: vec![
            [-0.5, -0.2, -0.8],
            [0.5, -0.2, -0.8],
            [0.5, 0.2, -0.8],
            [-0.5, 0.2, -0.8],
            [-0.5, -0.2, 0.8],
            [0.5, -0.2, 0.8],
            [0.5, 0.2, 0.8],
            [-0.5, 0.2, 0.8],
        ],
        triangles: vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [3, 7, 6],
            [3, 6, 2],
            [0, 4, 7],
            [0, 7, 3],
            [1, 2, 6],
            [1, 6, 5],
        ],
    };
    let nose = Shape::Cone {
        radius: 0.2,
        half_height: 0.25,
        center: [0., 0., 1.05],
        axis: [0., 0., 1.],
    };
    let cart = Shape::Compound {
        parts: vec![
            hull.clone(),
            wheel(-0.6, -0.5),
            wheel(0.6, -0.5),
            wheel(-0.6, 0.5),
            wheel(0.6, 0.5),
            nose.clone(),
        ],
    };
    cart.validate().unwrap();
    let info = cart.compound_properties(10., [0.; 3]).unwrap();
    let volume = 1. * 0.4 * 1.6 + 4. * PI * 0.16 * 0.2 + PI * 0.04 * 0.5 / 3.;
    near(info.aggregate.volume, volume, 1e-6);
    assert_eq!(info.parts.len(), 6);
    assert_eq!((info.parts[1].vertices, info.parts[1].triangles), (0, 0));
    near(info.parts[1].volume, PI * 0.16 * 0.2, 1e-6);
    near(info.aggregate.centroid[0], 0., 1e-9);
    assert!(info.aggregate.centroid[1] < 0. && info.aggregate.centroid[2] > 0.);
    // Parts may touch but not share volume, and may not nest.
    let clash = Shape::Compound {
        parts: vec![hull.clone(), wheel(-0.45, 0.)],
    };
    assert!(clash.validate().unwrap_err().contains("overlapping interiors"));
    assert!(
        Shape::Compound {
            parts: vec![hull.clone(), cart.clone()]
        }
        .validate()
        .is_err()
    );
    assert!(
        Shape::Compound {
            parts: vec![hull, cylinder(0., 1.)]
        }
        .validate()
        .is_err()
    );
    // The cart comes to rest on its wheels, level, with the hull clear.
    let mut w = Physics::default();
    put(
        &mut w,
        "cart",
        Body {
            mass: 10.,
            center_of_mass: info.aggregate.centered.center_of_mass,
            ..dynamic(cart.clone())
        },
        [0., 0.7, 0.],
    );
    let t = Terrain::default();
    run(&mut w, &t, 240);
    let p = w.pose("cart").unwrap();
    near(p.translation[1].into(), 0.6, 0.006);
    assert!(p.grounded && p.rotation[3] > 0.9999, "{p:?}");
    // Queries see each part with its exact surface.
    let ray = |origin, direction| {
        w.query(
            &void(),
            &PhysicsQuery::Ray {
                origin,
                direction,
                distance: 100.,
                filter: Default::default(),
            },
        )
        .unwrap()
    };
    let y = f64::from(p.translation[1]);
    let tread = &ray([0.6, 5., 0.2], [0., -1., 0.])[0];
    near(f64::from(tread.point[1]), y - 0.2 + (0.16f64 - 0.09).sqrt(), 2e-3);
    let tip = &ray([0., y as f32, 5.], [0., 0., -1.])[0];
    near(f64::from(tip.point[2]) - f64::from(p.translation[2]), 1.3, 2e-3);
    assert!(ray([0.3, 5., 0.95], [0., -1., 0.]).is_empty());
    assert_eq!(
        overlap(&w, cone(0.1, 0.1), [0.6, y as f32 + 0.25, 0.5])[0].id,
        "cart"
    );
    assert!(overlap(&w, cone(0.1, 0.1), [0.6, y as f32 + 0.4, 0.3]).is_empty());
}

fn walker() -> Body {
    Body {
        kind: BodyKind::Kinematic,
        ccd: true,
        ..dynamic(cylinder(0.3, 0.9))
    }
}
fn walk(w: &mut Physics, t: &Terrain, request: CharacterMove) -> Movement {
    let before = w.clone();
    let preview = w.move_and_slide(t, "walker", &request).unwrap();
    assert_eq!(before, *w);
    w.apply("walker", BodyAction::MoveAndSlide(request))
        .unwrap();
    run(w, t, 1);
    let m = w.pose("walker").unwrap().movement.clone().unwrap();
    assert_eq!(m, preview);
    m
}

#[test]
fn a_cylinder_walks_slides_steps_and_climbs() {
    let t = Terrain::default();
    let mut w = Physics::default();
    put(&mut w, "walker", walker(), [0., 0.9, 0.]);
    put(&mut w, "wall", fixed(cube(0.1, 3., 3.)), [1., 0., 0.]);
    put(&mut w, "post", fixed(cylinder(0.5, 2.)), [-0.2, 2., 2.3]);
    let m = walk(
        &mut w,
        &t,
        CharacterMove {
            displacement: [2., 0., 1.],
            ..Default::default()
        },
    );
    near(m.translation[0].into(), 0.6, 0.001);
    near(m.translation[2].into(), 1., 0.001);
    assert!(m.grounded && m.blocked && !m.stepped);
    assert_eq!(m.support.as_deref(), Some(GROUND_ID));
    // Walking on into a round post slides around it and never enters it.
    for _ in 0..30 {
        walk(
            &mut w,
            &t,
            CharacterMove {
                displacement: [-0.02, 0., 0.06],
                ..Default::default()
            },
        );
        let p = w.pose("walker").unwrap().translation;
        let apart = f64::from(p[0] + 0.2).hypot(f64::from(p[2] - 2.3));
        assert!(apart > 0.8 - 0.002, "{p:?}");
    }
    assert!(w.pose("walker").unwrap().translation[2] > 1.4);
    // A flat foot climbs a low step with headroom and refuses a tall one.
    for (riser, success) in [(0.2f32, true), (0.5, false)] {
        let mut w = Physics::default();
        put(&mut w, "walker", walker(), [0., 0.9, 0.]);
        put(
            &mut w,
            "step",
            fixed(cylinder(1., riser * 0.5)),
            [2., riser * 0.5, 0.],
        );
        let mut stepped = false;
        for _ in 0..40 {
            stepped |= walk(
                &mut w,
                &t,
                CharacterMove {
                    displacement: [0.05, 0., 0.],
                    ..Default::default()
                },
            )
            .stepped;
        }
        let p = w.pose("walker").unwrap();
        if success {
            assert!(stepped && p.grounded && p.translation[0] > 1.8, "{p:?}");
            near(p.translation[1].into(), f64::from(0.9 + riser), 0.001);
            assert_eq!(p.support.as_deref(), Some("step"));
        } else {
            assert!(!stepped && p.translation[0] < 0.8, "{p:?}");
        }
    }
    // The slant of a wide cone is a walkable slope up to the limit.
    for (limit, walkable) in [(40., true), (12., false)] {
        let mut w = Physics::default();
        put(&mut w, "hill", fixed(cone(8., 2.)), [10., 2., 0.]);
        put(&mut w, "walker", walker(), [1., 0.9, 0.]);
        for _ in 0..80 {
            walk(
                &mut w,
                &t,
                CharacterMove {
                    displacement: [0.05, 0., 0.],
                    max_slope_degrees: limit,
                    ..Default::default()
                },
            );
        }
        let p = w.pose("walker").unwrap();
        if walkable {
            // The leading edge of the flat foot rides the slant.
            let x = f64::from(p.translation[0]);
            assert!(x > 4. && p.grounded, "{p:?}");
            near(p.translation[1].into(), 0.9 + (x + 0.3 - 2.) * 0.5, 0.005);
            assert_eq!(p.support.as_deref(), Some("hill"));
        } else {
            assert!(p.translation[0] < 1.8, "{p:?}");
        }
    }
}

#[test]
fn cylinders_and_cones_float_by_their_submerged_volume() {
    let sea = Terrain {
        water: crate::Water::Sea,
        elevation: -5.,
        ..Default::default()
    };
    let mut w = Physics::default();
    // Half as dense as the water, so half of the height is under it.
    put(
        &mut w,
        "can",
        Body {
            buoyancy: 2.,
            ..dynamic(cylinder(0.5, 0.3))
        },
        [0., -1., 0.],
    );
    put(
        &mut w,
        "spike",
        Body {
            buoyancy: 2.,
            ..dynamic(cone(0.4, 0.4))
        },
        [3., -1., 0.],
    );
    run(&mut w, &sea, 30);
    assert!(w.pose("can").unwrap().velocity[1] > 0.);
    assert!(w.pose("spike").unwrap().velocity[1] > 0.);
    run(&mut w, &sea, 900);
    let can = w.pose("can").unwrap();
    near(can.translation[1].into(), 0., 0.015);
    assert!(can.rotation[3] > 0.999, "{can:?}");
    let spike = w.pose("spike").unwrap();
    assert!(vec(spike.velocity).length() < 0.05, "{spike:?}");
    assert!(spike.translation[1].abs() < 0.4, "{spike:?}");
}
