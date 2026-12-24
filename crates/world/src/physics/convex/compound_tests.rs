use super::*;

fn placed(mut shape: Shape, center: V, orientation: Q) -> Shape {
    let Shape::Convex { vertices, .. } = &mut shape else {
        unreachable!()
    };
    for p in vertices {
        *p = arr(center + orientation * vec(*p))
    }
    shape
}
fn brick(center: [f32; 3], extents: [f32; 3]) -> Shape {
    placed(block(extents), vec(center), Q::IDENTITY)
}
fn joined(parts: Vec<Shape>) -> Shape {
    Shape::Compound { parts }
}
fn arch() -> Shape {
    joined(vec![
        brick([-1.5, 0., 0.], [0.5, 1.5, 0.3]),
        brick([1.5, 0., 0.], [0.5, 1.5, 0.3]),
        brick([0., 1.85, 0.], [2., 0.35, 0.3]),
    ])
}
fn half(scale: f64, origin: V, q: Q) -> Shape {
    placed(block([scale as f32; 3]), origin, q)
}
#[test]
fn exact_touching_and_penetration_are_scale_aware() {
    for scale in [0.001f64, 0.025, 0.5, 2., 10., 200.] {
        for q in [Q::IDENTITY, Q::from_scaled_axis(dvec3(0.21, -0.18, 0.47))] {
            let origin = dvec3(0.4, -0.1, 0.05) * scale;
            let pair = |offset: f64| {
                joined(vec![
                    half(scale, origin + q * (V::X * (-scale)), q),
                    half(scale, origin + q * (V::X * (scale + offset)), q),
                ])
            };
            let measured = pair(0.).compound_properties(7., [0.; 3]).unwrap();
            assert!((measured.aggregate.volume / (16. * scale.powi(3)) - 1.).abs() < 2e-6);
            let tol = measured.contact_tolerance;
            assert!(tol > 0. && tol <= scale * 1e-4);
            assert!(pair(-0.125 * tol).validate().is_ok());
            assert!(pair(0.125 * tol).validate().is_ok());
            assert!(
                pair(-4. * tol)
                    .validate()
                    .unwrap_err()
                    .contains("overlapping interiors")
            );
            assert!(pair(-0.5 * scale).validate().is_err());
        }
    }
    let a = brick([800., 0., 0.], [0.003, 1., 1.]);
    assert!(joined(vec![a.clone(), a]).validate().is_err());
    // Both boxes have identical bounds. Interior rejection needs SAT.
    let pieces = joined(vec![
        wedge(),
        placed(wedge(), V::ZERO, Q::from_xyzw(0., 0., 1., 0.)),
    ]);
    let info = pieces.compound_properties(8., [0.; 3]).unwrap();
    assert_eq!(info.aggregate.volume, 8.);
    near(vec(info.aggregate.frame.inertia), V::splat(16. / 3.), 1e-6);
    near(V::from_array(info.aggregate.centroid), V::ZERO, 1e-12);
}

#[test]
fn limits_bad_members_and_invalid_snapshots_fail_atomically() {
    let dense = |n: usize, sides: u16| {
        let mut v = vec![];
        let mut t = vec![];
        for z in [-0.1, 0.1] {
            for i in 0..sides {
                let p = Q::from_rotation_z((i as f64) * std::f64::consts::TAU / f64::from(sides))
                    * V::X;
                v.push(arr(p + V::Z * (z + n as f64)));
            }
        }
        for i in 0..sides {
            let j = (i + 1) % sides;
            t.extend([[i, j, j + sides], [i, j + sides, i + sides]]);
            if i >= 2 {
                t.extend([[0, i, i - 1], [sides, i + sides - 1, i + sides]])
            }
        }
        Shape::Convex {
            vertices: v,
            triangles: t,
        }
    };
    let full = joined((0..4).map(|i| dense(i, 32)).collect());
    let max = full.compound_properties(1e6, [0.; 3]).unwrap();
    assert_eq!((max.vertices, max.triangles), (256, 496));
    assert_eq!(max.parts.last().unwrap().first_triangle, 372);
    dynamic(full).validate().unwrap();
    joined((0..24).map(|i| dense(i, 8)).collect())
        .validate()
        .unwrap();
    let overflow = joined((0..257).map(|i| dense(i, 32)).collect());
    assert!(overflow.validate().unwrap_err().contains("1–256"));
    let mut w = free();
    body_at(&mut w, "gate", &dynamic(arch()), [1., 2., 3.]);
    let before = w.clone();
    for invalid in [
        joined(vec![]),
        joined(vec![Shape::Sphere { radius: 0.3 }]),
        joined(vec![arch()]),
        joined(vec![floor()]),
        joined(vec![tetra(); compound::MAX_PARTS + 1]),
        joined(vec![tetra(), tetra()]),
        overflow,
    ] {
        assert!(
            w.insert("invalid", &fixed(invalid.clone()), [0.; 3], IDENTITY)
                .is_err()
        );
        assert!(
            w.query(
                &void(),
                &PhysicsQuery::Overlap {
                    shape: invalid,
                    translation: [0.; 3],
                    rotation: IDENTITY,
                    filter: Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(w, before);
    }
    let mut archive = serde_json::to_value(&w).unwrap();
    let parts = &mut archive["bodies"]["gate"]["body"]["shape"]["parts"];
    parts[0] = parts[1].clone();
    assert!(serde_json::from_value::<Physics>(archive).is_err());
    for m in [0.0001, 1.0e7, f32::NAN] {
        assert!(arch().compound_properties(m, [0.; 3]).is_err());
    }
    let low = Body {
        mass: 0.001,
        ..dynamic(joined(vec![block([1e-5; 3])]))
    };
    assert!(low.validate().is_err());
    let high = Body {
        mass: 1e6,
        center_of_mass: [-1000.; 3],
        ..dynamic(joined(vec![brick([999.; 3], [1.; 3])]))
    };
    assert!(high.validate().unwrap_err().contains("principal moments"));
    let tiny = joined(vec![block([2e-6; 3])]);
    assert!(tiny.validate().unwrap_err().contains("volume"));
    let normal = arch();
    for m in [0.001, 1e6] {
        Body {
            mass: m,
            ..dynamic(normal.clone())
        }
        .validate()
        .unwrap();
    }
}

#[test]
fn disjoint_volume_mass_shares_inertia_and_liquid_centroid() {
    let shape = joined(vec![
        brick([-1., 0., 0.], [1.; 3]),
        brick([1., 1., 0.], [0.5; 3]),
    ]);
    let props = shape.compound_properties(9., [0.; 3]).unwrap();
    assert_eq!((props.vertices, props.triangles), (16, 24));
    assert_eq!(props.aggregate.volume, 9.);
    assert_eq!(props.parts[0].mass, 8.);
    assert_eq!(props.parts[1].mass, 1.);
    assert_eq!(
        (props.parts[1].first_vertex, props.parts[1].first_triangle),
        (8, 12)
    );
    near(
        V::from_array(props.aggregate.centroid),
        dvec3(-7., 1., 0.) / 9.,
        1e-12,
    );
    let tensor = M::from_cols_array_2d(&[[6.5, -1., 0.], [-1., 14.5, 0.], [0., 0., 15.5]]);
    assert!(tensor.abs_diff_eq(M::from_cols_array_2d(&props.aggregate.frame.tensor), 1e-12));
    let h = prepare(&shape).unwrap().unwrap();
    let (weight, center) = h.submerged(V::Y, 0.);
    assert!((weight - 4. / 9.).abs() < 1e-12);
    near(center, dvec3(-1., -0.5, 0.), 1e-12);
    let mut w = free();
    let b = Body {
        mass: 9.,
        ..dynamic(shape)
    };
    body_at(&mut w, "load", &b, [0.; 3]);
    let spin = dvec3(0.2, -0.1, 0.3);
    w.apply("load", BodyAction::AngularImpulse(arr(tensor * spin)))
        .unwrap();
    near(vec(w.pose("load").unwrap().angular_velocity), spin, 1e-6);
    assert_ne!(w.principal_orientation("load"), Some(IDENTITY));
    w.apply(
        "load",
        BodyAction::MassProperties(MassProperties {
            center_of_mass: Some(props.aggregate.centered.center_of_mass),
            keep: Keep::Momentum,
            ..Default::default()
        }),
    )
    .unwrap();
    let shifted = M::from_cols_array_2d(&props.aggregate.centered.tensor);
    near(
        shifted * vec(w.pose("load").unwrap().angular_velocity),
        tensor * spin,
        1e-5,
    );
    let mut restored: Physics = serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap();
    for _ in 0..96 {
        w.step(&void(), 0.).unwrap();
        restored.step(&void(), 0.).unwrap();
        assert_eq!(w, restored);
    }
}

#[test]
fn arch_opening_is_clear_and_wide_query_returns_only_one_body() {
    let mut w = free();
    body_at(&mut w, "arch", &fixed(arch()), [0.; 3]);
    let shoot = |s: Shape, x: f32| PhysicsQuery::Sweep {
        shape: s,
        translation: [x, 0., 3.],
        displacement: [0., 0., -6.],
        rotation: IDENTITY,
        filter: Default::default(),
    };
    assert!(ray(&w, [0., 0., 3.], [0., 0., -1.]).is_empty());
    assert!(ray(&w, [0., 1.5, 3.], [0., 0., -1.]).len() == 1);
    let small = joined(vec![
        brick([-0.4, 0., 0.], [0.18; 3]),
        brick([0.4, 0., 0.], [0.18; 3]),
    ]);
    let large = joined(vec![
        brick([-1.4, 0., 0.], [0.18; 3]),
        brick([1.4, 0., 0.], [0.18; 3]),
    ]);
    for s in [
        small,
        Shape::Capsule {
            radius: 0.18,
            half_height: 0.6,
        },
        block([0.18; 3]),
    ] {
        assert!(w.query(&void(), &shoot(s, 0.)).unwrap().is_empty());
    }
    let q = shoot(large, 0.);
    let hits = w.query(&void(), &q).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(w.query_index().query(&void(), &q).unwrap(), hits);
    assert_eq!(hits[0].id, "arch");
    assert!((hits[0].distance - 2.52).abs() < 1e-5, "{hits:?}");
    near(vec(hits[0].normal), V::Z, 1e-6);
    assert_eq!(
        overlap(
            &w,
            Shape::Box {
                half_extents: [1.2, 0.3, 0.2]
            },
            [0.; 3]
        )
        .len(),
        1
    );
    let k = geometry(
        Shape::Capsule {
            radius: 0.18,
            half_height: 0.6,
        },
        BodyKind::Kinematic,
    );
    body_at(&mut w, "walker", &k, [0., 0., 2.]);
    w.apply(
        "walker",
        BodyAction::MoveAndSlide(CharacterMove {
            displacement: [0., 0., -4.],
            ..Default::default()
        }),
    )
    .unwrap();
    w.step(&void(), 0.).unwrap();
    near(
        vec(w.pose("walker").unwrap().translation),
        V::Z * (-2.),
        1e-5,
    );
}

#[test]
fn moving_assembly_rotates_about_common_origin_and_emits_one_sensor_pair() {
    let mut w = Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        substeps: 1,
        ..Default::default()
    })
    .unwrap();
    let bar = joined(vec![
        brick([1.4, 0., 0.], [0.07; 3]),
        brick([-1.4, 0., 0.], [0.07; 3]),
    ]);
    let sensor = joined(vec![
        brick([1., 0., -1.], [0.055; 3]),
        brick([-1., 0., 1.], [0.055; 3]),
    ]);
    body_at(
        &mut w,
        "bar",
        &Body {
            ccd: true,
            ..geometry(bar, BodyKind::Kinematic)
        },
        [0.; 3],
    );
    body_at(
        &mut w,
        "passage",
        &Body {
            sensor: true,
            ..fixed(sensor)
        },
        [0.; 3],
    );
    w.apply(
        "bar",
        BodyAction::KinematicTarget {
            translation: [0.; 3],
            rotation: quat_array(Q::from_rotation_y(std::f64::consts::FRAC_PI_2)),
        },
    )
    .unwrap();
    w.step(&void(), 0.).unwrap();
    assert_eq!(w.events().len(), 1);
    assert!(w.events()[0].sensor && w.events()[0].phase == ContactPhase::Begin);
    w.step(&void(), 0.).unwrap();
    assert_eq!(w.events()[0].phase, ContactPhase::End);
}

#[test]
fn assembly_rests_on_mesh_and_terrain_with_both_feet() {
    for mesh in [true, false] {
        let mut w = Physics::default();
        let terrain = if mesh {
            body_at(&mut w, "floor", &fixed(floor()), [0.; 3]);
            void()
        } else {
            Terrain::default()
        };
        let props = arch().compound_properties(8., [0.; 3]).unwrap();
        body_at(
            &mut w,
            "assembly",
            &Body {
                center_of_mass: props.aggregate.centered.center_of_mass,
                mass: 8.,
                ccd: true,
                ..dynamic(arch())
            },
            [0., 2., 0.],
        );
        for _ in 0..180 {
            w.step(&terrain, 0.).unwrap()
        }
        let p = w.pose("assembly").unwrap();
        assert!(
            p.grounded && (p.translation[1] - 1.5).abs() < 0.005,
            "{p:?}"
        );
        assert!(
            vec(p.angular_velocity).length() < 0.005 && p.rotation[3] > 0.999,
            "{p:?}"
        );
        assert!(ray(&w, [0., 1., 2.], [0., 0., -1.]).is_empty());
    }
}

#[test]
fn sphere_does_not_snag_on_a_tessellated_flat_span() {
    let mut w = Physics::default();
    let span = joined(vec![
        brick([-1., -0.2, 0.], [1., 0.2, 1.]),
        brick([1., -0.2, 0.], [1., 0.2, 1.]),
    ]);
    body_at(
        &mut w,
        "ground",
        &Body {
            friction: 0.,
            ..fixed(span)
        },
        [0.; 3],
    );
    body_at(
        &mut w,
        "ball",
        &Body {
            friction: 0.,
            velocity: [1., 0., 0.],
            ccd: true,
            ..dynamic(Shape::Sphere { radius: 0.25 })
        },
        [-0.791, 0.25, 0.],
    );
    for _ in 0..96 {
        w.step(&void(), 0.).unwrap()
    }
    let p = w.pose("ball").unwrap();
    near(vec(p.velocity), V::X, 0.002);
    near(vec(p.translation), dvec3(0.809, 0.25, 0.), 0.002);
}

#[test]
fn queries_inside_a_join_and_on_a_reentrant_edge_keep_a_hit() {
    let mut w = free();
    let span = joined(vec![
        brick([-1., 0., 0.], [1.; 3]),
        brick([1., 0., 0.], [1.; 3]),
    ]);
    body_at(&mut w, "span", &fixed(span), [0.; 3]);
    let point = ray(&w, [0.; 3], [1., 0., 0.]);
    assert_eq!(point.len(), 1);
    assert_eq!(point[0].distance, 0.);
    let ball = Shape::Sphere { radius: 0.1 };
    let inside = overlap(&w, ball.clone(), [0.; 3]);
    assert_eq!(inside.len(), 1);
    assert!(inside[0].penetration > 0.09);
    let cast = w
        .query(
            &void(),
            &PhysicsQuery::Sweep {
                shape: ball,
                translation: [0.; 3],
                rotation: IDENTITY,
                displacement: [0., 3., 0.],
                filter: Default::default(),
            },
        )
        .unwrap();
    assert_eq!(cast.len(), 1);
    assert_eq!(cast[0].distance, 0.);
    let mut w = free();
    let edge = joined(vec![
        brick([-1., 1., 0.], [1.; 3]),
        brick([1., -1., 0.], [1.; 3]),
    ]);
    body_at(&mut w, "edge", &fixed(edge), [0.; 3]);
    let hit = ray(&w, [-1., -1., 0.], [1., 1., 0.]);
    assert_eq!(hit.len(), 1);
    assert!((hit[0].distance - std::f32::consts::SQRT_2).abs() < 1e-5);
}

#[test]
fn skew_edges_touch_on_a_separating_axis_outside_the_face_normals() {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};
    let tilt = Q::from_scaled_axis(dvec3(0.25, -0.47, 0.19));
    let qa = tilt * Q::from_rotation_x(FRAC_PI_4);
    let qb = tilt * Q::from_rotation_z(FRAC_PI_2) * Q::from_rotation_x(FRAC_PI_4);
    for scale in [0.0001, 0.001, 0.01, 1., 100.] {
        let pair = |d: f64| {
            joined(vec![
                half(scale, tilt * (V::NEG_Z * (SQRT_2 * scale)), qa),
                half(scale, tilt * (V::Z * (SQRT_2 * scale + d)), qb),
            ])
        };
        let report = pair(0.).compound_properties(2., [0.; 3]).unwrap();
        let tol = report.contact_tolerance;
        pair(tol * 4.).validate().unwrap();
        let err = pair(-tol * 4.).validate().unwrap_err();
        assert!(err.contains("overlapping interiors"), "{scale} {err}");
    }
}

#[test]
fn compound_spinning_casts_are_symmetric_and_preserve_offset_pivots() {
    let targets = [
        arch(),
        wedge(),
        block([0.07, 0.3, 0.5]),
        Shape::Box {
            half_extents: [0.3, 0.5, 0.8],
        },
        Shape::Sphere { radius: 0.12 },
        Shape::Capsule {
            radius: 0.1,
            half_height: 0.4,
        },
    ];
    sample_casts(&arch(), &targets, 180, false);
}

#[test]
fn flat_water_samples_each_hull_independently_at_the_bank() {
    let t = Terrain {
        water: crate::Water::Sea,
        brushes: vec![crate::terrain::Brush {
            center: [0.; 2],
            radius: 4.,
            core: 0.9,
            add: -2.,
            level: None,
        }],
        ..Default::default()
    };
    t.validate().unwrap();
    let shape = joined(vec![
        brick([-3., 0., 0.], [0.5; 3]),
        brick([3., 0., 0.], [0.5; 3]),
    ]);
    let definition = prepare(&shape).unwrap().unwrap();
    for (shift, expected) in [(0., 0.5), (3., 0.25), (5., 0.25), (10., 0.)] {
        let c = geometry::Collider {
            shape: &shape,
            tree: None,
            hull: Some(&definition),
            p: vec([shift, 0., 0.]),
            q: Q::IDENTITY,
        };
        let wet = geometry::surface::immersion(c, &t, 0.);
        assert!((expected - wet).abs() < 1e-10, "{shift}: {wet}");
    }
}
