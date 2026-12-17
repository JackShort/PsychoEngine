use super::*;
use crate::Landform;
use glam::DMat3 as M;

fn wedge() -> Shape {
    Shape::Convex {
        vertices: vec![
            [-1., -1., -1.],
            [1., -1., -1.],
            [-1., 1., -1.],
            [-1., -1., 1.],
            [1., -1., 1.],
            [-1., 1., 1.],
        ],
        triangles: vec![
            [0, 2, 1],
            [3, 4, 5],
            [0, 1, 4],
            [0, 4, 3],
            [1, 2, 5],
            [1, 5, 4],
            [2, 0, 3],
            [2, 3, 5],
        ],
    }
}
fn tetra() -> Shape {
    Shape::Convex {
        vertices: vec![[0., 0., 0.], [2., 0., 0.], [0., 3., 0.], [0., 0., 4.]],
        triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
    }
}
fn block(h: [f32; 3]) -> Shape {
    let [x, y, z] = h;
    Shape::Convex {
        vertices: vec![
            [-x, -y, -z],
            [x, -y, -z],
            [x, y, -z],
            [-x, y, -z],
            [-x, -y, z],
            [x, -y, z],
            [x, y, z],
            [-x, y, z],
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
    }
}
fn geometry(shape: Shape, kind: BodyKind) -> Body {
    Body {
        shape,
        kind,
        ..Default::default()
    }
}
fn fixed(shape: Shape) -> Body {
    geometry(shape, BodyKind::Static)
}
fn dynamic(shape: Shape) -> Body {
    geometry(shape, BodyKind::Dynamic)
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
fn quat_array(q: Q) -> [f32; 4] {
    q.to_array().map(|x| x as f32)
}
fn near(a: V, b: V, tol: f64) {
    assert!(a.distance(b) < tol, "{a:?} vs {b:?}")
}
fn body_at(w: &mut Physics, id: &str, b: &Body, p: [f32; 3]) {
    w.insert(id, b, p, IDENTITY).unwrap()
}
fn ray(w: &Physics, p: [f32; 3], d: [f32; 3]) -> Vec<Hit> {
    w.query(
        &void(),
        &PhysicsQuery::Ray {
            origin: p,
            direction: d,
            distance: 100.,
            filter: Default::default(),
        },
    )
    .unwrap()
}
fn overlap(w: &Physics, shape: Shape, p: [f32; 3]) -> Vec<Hit> {
    w.query(
        &void(),
        &PhysicsQuery::Overlap {
            translation: p,
            shape,
            rotation: IDENTITY,
            filter: Default::default(),
        },
    )
    .unwrap()
}

#[test]
fn topology_and_domain_reject_bad_polyhedra_without_mutation() {
    let mut w = free();
    for i in 0..13 {
        let mut shape = block([1.; 3]);
        let Shape::Convex {
            vertices: v,
            triangles: t,
        } = &mut shape
        else {
            unreachable!()
        };
        match i {
            0 => {
                v.pop();
            }
            1 => t[2][2] = 5,
            2 => {
                t.pop();
            }
            3 => t[0].swap(1, 2),
            4 => t.iter_mut().for_each(|f| f.swap(1, 2)),
            5 => v.push([0.; 3]),
            6 => v[7] = v[0],
            7 => v[6] = [0.; 3],
            8 => v[1][2] = f32::NAN,
            9 => v[4][0] = 1001.,
            10 => t.push(t[0]),
            11 => v.resize(65, [0.; 3]),
            _ => t.resize(125, [0, 1, 2]),
        }
        assert!(shape.validate().is_err(), "invalid case {i}");
        assert!(
            w.insert("bad", &dynamic(shape.clone()), [0.; 3], IDENTITY)
                .is_err()
        );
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
    assert!(
        flat.insert("flat", &dynamic(wedge()), [0.; 3], IDENTITY)
            .is_err()
    );
    assert!(
        flat.query(
            &void(),
            &PhysicsQuery::Overlap {
                shape: tetra(),
                translation: [0.; 3],
                rotation: IDENTITY,
                filter: Default::default()
            }
        )
        .is_err()
    );
}

#[test]
fn uniform_tetra_tensor_pivots_and_mass_mutations() {
    let shape = tetra();
    let info = shape.convex_properties(5., [0.; 3]).unwrap();
    assert_eq!(info.volume, 4.);
    assert_eq!(info.centroid, [0.5, 0.75, 1.]);
    assert_eq!(info.faces, 4);
    assert_eq!(info.edges, 6);
    let tensor = M::from_cols_array_2d(&[[12.5, -1.5, -2.], [-1.5, 10., -3.], [-2., -3., 6.5]]);
    assert!(tensor.abs_diff_eq(M::from_cols_array_2d(&info.frame.tensor), 1e-12));
    let com = V::from_array(info.centroid);
    let cross = M::from_cols(com * com.x, com * com.y, com * com.z);
    let centered = tensor - (M::IDENTITY * com.length_squared() - cross) * 5.;
    assert!(centered.abs_diff_eq(M::from_cols_array_2d(&info.centered.tensor), 1e-12));
    let b = Body {
        mass: 5.,
        ..dynamic(shape)
    };
    assert!(b.inertia_orientation.is_none());
    assert_ne!(b.principal_orientation(), IDENTITY);
    let mut w = free();
    let q = Q::from_scaled_axis(dvec3(0.2, -0.4, 0.9));
    w.insert("tilted", &b, [1., -1., 1.], quat_array(q))
        .unwrap();
    assert_eq!(w.center_of_mass("tilted"), Some([1., -1., 1.]));
    assert_eq!(w.axis_inertia("tilted"), Some([12.5, 10., 6.5]));
    assert_eq!(
        w.principal_orientation("tilted"),
        Some(info.frame.inertia_orientation)
    );
    assert_eq!(w.principal_inertia("tilted"), Some(info.frame.inertia));
    let expected = dvec3(0.1, 0.2, 0.3);
    w.apply(
        "tilted",
        BodyAction::AngularImpulse(arr(q * (tensor * expected))),
    )
    .unwrap();
    near(
        vec(w.pose("tilted").unwrap().angular_velocity),
        q * expected,
        2e-6,
    );
    let p = w.pose("tilted").unwrap().translation;
    w.apply(
        "tilted",
        BodyAction::MassProperties(MassProperties {
            center_of_mass: Some(arr(com)),
            auto_inertia: true,
            keep: Keep::Momentum,
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(w.pose("tilted").unwrap().translation, p);
    let after = vec(w.pose("tilted").unwrap().angular_velocity);
    near(centered * (q.conjugate() * after), tensor * expected, 5e-6);
    assert_eq!(w.principal_inertia("tilted"), Some(info.centered.inertia));
    assert_eq!(
        w.principal_orientation("tilted"),
        Some(info.centered.inertia_orientation)
    );
    w.apply(
        "tilted",
        BodyAction::MassProperties(MassProperties {
            inertia: Some([1., 2., 2.]),
            inertia_orientation: Some(quat_array(q)),
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(w.principal_inertia("tilted"), Some([1., 2., 2.]));
    w.apply(
        "tilted",
        BodyAction::MassProperties(MassProperties {
            auto_inertia: true,
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(w.principal_inertia("tilted"), Some(info.centered.inertia));
}

#[test]
fn volumetric_buoyancy_clips_hull_and_recovers_offset_wet_centroid() {
    let h = prepare(&block([1.; 3])).unwrap().unwrap();
    assert_eq!(h.faces.len(), 6);
    assert_eq!(h.edges.len(), 12);
    for (level, fraction, y) in [
        (-1., 0., 0.),
        (-0.25, 0.375, -0.625),
        (0., 0.5, -0.5),
        (1., 1., 0.),
        (4., 1., 0.),
    ] {
        let (f, center) = h.submerged(V::Y, level);
        assert!((f - fraction).abs() < 1e-12);
        near(center, V::Y * y, 1e-12);
    }
    let (f, center) = h.submerged((V::Y + V::X).normalize(), 0.);
    assert!((f - 0.5).abs() < 1e-12);
    near(center, -(V::Y + V::X) / 3., 1e-12);
    let t = prepare(&tetra()).unwrap().unwrap();
    let (f, center) = t.submerged(V::Z, 2.);
    assert!((f - 0.875).abs() < 1e-12);
    near(
        center,
        (dvec3(0.5, 0.75, 1.) - dvec3(0.25, 0.375, 2.5) / 8.) / 0.875,
        1e-12,
    );
}

#[test]
fn rounded_features_exact_rays_inside_contacts_and_segment_crossing() {
    let mut w = free();
    body_at(&mut w, "slope", &fixed(wedge()), [0.; 3]);
    assert!(ray(&w, [0.8, 0.8, 10.], [0., 0., -1.]).is_empty());
    let h = &ray(&w, [0.25, 3., 0.], [0., -1., 0.])[0];
    near(vec(h.point), dvec3(0.25, -0.25, 0.), 1e-6);
    near(vec(h.normal), (V::X + V::Y).normalize(), 1e-6);
    assert!((h.distance - 3.25).abs() < 1e-6);
    let inside = &ray(&w, [-0.8, -0.4, 0.], [0., 1., 0.])[0];
    assert_eq!(inside.distance, 0.);
    near(vec(inside.normal), -V::X, 1e-6);
    near(vec(inside.point), dvec3(-1., -0.4, 0.), 1e-6);
    // A plane expansion falsely includes the region past this diagonal edge.
    assert!(overlap(&w, Shape::Sphere { radius: 0.16 }, [0.1, 0.1, 1.1]).is_empty());
    let hit = &overlap(&w, Shape::Sphere { radius: 0.18 }, [0.1, 0.1, 1.1])[0];
    near(vec(hit.normal), V::ONE.normalize(), 1e-6);
    near(vec(hit.point), V::Z, 1e-6);
    assert!((hit.penetration - (0.18 - 0.03f32.sqrt())).abs() < 1e-6);
    let capsule = Shape::Capsule {
        radius: 0.25,
        half_height: 0.5,
    };
    let hit = &overlap(&w, capsule, [0.1, 0.6, 0.])[0];
    near(vec(hit.normal), (V::X + V::Y).normalize(), 1e-6);
    near(vec(hit.point), V::ZERO, 1e-6);
    let mut w = free();
    body_at(&mut w, "slab", &fixed(block([1., 1., 0.1])), [0.; 3]);
    let crossing = Shape::Capsule {
        radius: 0.25,
        half_height: 2.,
    };
    let hit = &overlap(&w, crossing, [0., 0., 0.05])[0];
    near(vec(hit.normal), V::Z, 1e-6);
    assert!((hit.penetration - 0.3).abs() < 1e-6);
    assert!((hit.point[2] - 0.1).abs() < 1e-6);
    assert!(hit.point[1].abs() <= 1.00001);
}

fn floor() -> Shape {
    Shape::Mesh {
        vertices: vec![[-3., 0., -3.], [3., 0., -3.], [3., 0., 3.], [-3., 0., 3.]],
        triangles: vec![[0, 2, 1], [0, 2, 3]],
    }
}

#[test]
fn continuous_projection_against_round_box_mesh_and_convex() {
    for (shape, surface) in [
        (Shape::Sphere { radius: 0.5 }, 0.5),
        (
            Shape::Capsule {
                radius: 0.25,
                half_height: 0.25,
            },
            0.5,
        ),
        (
            Shape::Box {
                half_extents: [0.8, 0.5, 0.8],
            },
            0.5,
        ),
        (block([0.8, 0.5, 0.8]), 0.5),
        (floor(), 0.),
    ] {
        let mut w = free();
        let target = fixed(shape);
        body_at(&mut w, "floor", &target, [0.; 3]);
        let incoming = block([0.35, 0.25, 0.45]);
        let q = PhysicsQuery::Sweep {
            shape: incoming.clone(),
            translation: [0., 2., 0.],
            rotation: IDENTITY,
            displacement: [0., -5., 0.],
            filter: Default::default(),
        };
        let hits = w.query(&void(), &q).unwrap();
        assert_eq!(hits.len(), 1, "{target:?}");
        let h = &hits[0];
        assert!(
            (h.distance - (2. - 0.25 - surface)).abs() < 1e-5,
            "{h:?} {target:?}"
        );
        near(vec(h.normal), V::Y, 1e-5);
        assert!((h.point[1] - surface).abs() < 1e-6, "{h:?}");
        assert_eq!(hits, w.query_index().query(&void(), &q).unwrap());
        let touches = overlap(&w, incoming, [0., surface + 0.2, 0.]);
        assert_eq!(touches.len(), 1, "{target:?}");
        assert!((touches[0].penetration - 0.05).abs() < 1e-6);
    }
}

#[test]
fn mating_sloping_prisms_do_not_separate_at_release() {
    let mut w = free();
    let q = [0., 0., 1., 0.];
    let center = arr(-(V::X + V::Y) / 3.);
    let b = Body {
        center_of_mass: center,
        ..dynamic(wedge())
    };
    body_at(&mut w, "left", &b, [0.; 3]);
    w.insert("right", &b, [0.; 3], q).unwrap();
    let c = |id: &str| geometry::Collider::from_entry(&w.0.bodies[id]);
    let patch = geometry::contacts(c("right"), c("left"), 1e-6);
    assert_eq!(patch.contacts().len(), 4);
    for contact in patch.contacts() {
        near(contact.n, (V::X + V::Y).normalize(), 1e-8);
        assert!(contact.gap.abs() < 1e-9);
    }
    for _ in 0..120 {
        w.step(&void(), 0.).unwrap();
        for (_, pose) in w.poses() {
            assert_eq!(pose.translation, [0.; 3]);
            assert_eq!(pose.velocity, [0.; 3]);
            assert_eq!(pose.angular_velocity, [0.; 3]);
        }
    }
    w.apply("right", BodyAction::Impulse([1., 1., 0.])).unwrap();
    for _ in 0..4 {
        w.step(&void(), 0.).unwrap()
    }
    assert!(w.pose("right").unwrap().translation[1] > 0.06);
    assert_eq!(w.pose("left").unwrap().translation, [0.; 3]);
}

#[test]
fn convex_impact_sensor_terrain_and_checkpoint_recovery() {
    let mut w = free();
    body_at(
        &mut w,
        "sensor",
        &Body {
            sensor: true,
            ..fixed(block([0.012, 1., 1.]))
        },
        [-1., 0., 0.],
    );
    body_at(&mut w, "stop", &fixed(block([0.012, 1., 1.])), [0.; 3]);
    body_at(
        &mut w,
        "dart",
        &Body {
            ccd: true,
            velocity: [350., 0., 0.],
            lock_rotation: true,
            ..dynamic(block([0.005, 0.04, 0.04]))
        },
        [-2., 0., 0.],
    );
    w.step(&void(), 0.).unwrap();
    assert!(w.pose("dart").unwrap().translation[0] < -0.015);
    assert!(
        w.events()
            .iter()
            .any(|e| e.sensor && (e.a == "sensor" || e.b == "sensor"))
    );
    assert!(w.events().iter().any(|e| !e.sensor && e.impulse > 0.));
    let snapshot = serde_json::to_vec(&w).unwrap();
    let mut again: Physics = serde_json::from_slice(&snapshot).unwrap();
    assert_eq!(again, w);
    for _ in 0..12 {
        w.step(&void(), 0.).unwrap();
        again.step(&void(), 0.).unwrap();
        assert_eq!(again, w);
    }
    let mut bad: serde_json::Value = serde_json::from_slice(&snapshot).unwrap();
    bad["bodies"]["stop"]["body"]["shape"]["triangles"][0][1] = serde_json::json!(500);
    assert!(serde_json::from_value::<Physics>(bad).is_err());
    let mut ground = Physics::default();
    body_at(&mut ground, "box", &dynamic(block([0.5; 3])), [0., 2.5, 0.]);
    for _ in 0..180 {
        ground.step(&Terrain::default(), 0.).unwrap()
    }
    let p = ground.pose("box").unwrap();
    assert!(
        p.grounded && (p.translation[1] - 0.5).abs() < 0.002,
        "{p:?}"
    );
}

#[test]
fn kinematic_solid_transports_rigid_rider_and_boxes_rest_across_mesh_seam() {
    let mut w = Physics::default();
    body_at(
        &mut w,
        "lift",
        &geometry(block([2., 0.1, 2.]), BodyKind::Kinematic),
        [0.; 3],
    );
    body_at(
        &mut w,
        "rider",
        &Body {
            lock_rotation: true,
            ..dynamic(Shape::Box {
                half_extents: [0.3, 0.5, 0.3],
            })
        },
        [0., 0.6, 0.],
    );
    for step in 0..90 {
        w.apply(
            "lift",
            BodyAction::KinematicTarget {
                translation: [0., step as f32 / 120., 0.],
                rotation: IDENTITY,
            },
        )
        .unwrap();
        w.step(&void(), 0.).unwrap();
    }
    let p = w.pose("rider").unwrap();
    assert!(
        p.grounded && (p.translation[1] - 1.34167).abs() < 0.01,
        "{p:?}"
    );
    let mut w = Physics::default();
    body_at(&mut w, "mesh", &fixed(floor()), [0.; 3]);
    body_at(
        &mut w,
        "lower",
        &dynamic(block([0.65, 0.4, 0.55])),
        [0., 0.55, 0.],
    );
    body_at(
        &mut w,
        "upper",
        &dynamic(block([0.35, 0.25, 0.4])),
        [0., 1.2, 0.],
    );
    for _ in 0..300 {
        w.step(&void(), 0.).unwrap()
    }
    let lo = w.pose("lower").unwrap();
    let hi = w.pose("upper").unwrap();
    assert!(
        (lo.translation[1] - 0.4).abs() < 0.004 && lo.grounded,
        "{lo:?}"
    );
    assert!(
        (hi.translation[1] - 1.05).abs() < 0.01 && hi.grounded,
        "{hi:?}"
    );
    assert!(
        vec(hi.angular_velocity).length() < 0.05 && vec(hi.velocity).length() < 0.02,
        "{hi:?}"
    );
}

#[test]
fn edge_cross_axes_match_exhaustive_projection_for_skew_world_pairs() {
    let sha = wedge();
    let shb = tetra();
    let a = prepare(&sha).unwrap().unwrap();
    let b = prepare(&shb).unwrap().unwrap();
    let mut state = 53702625u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state as f64) / 2147483648. - 1.
    };
    let mut offset = || dvec3(next(), next(), next());
    let (mut hits, mut edge_rejects) = (0, 0);
    for trial in 0..900 {
        let ca = geometry::Collider {
            shape: &sha,
            hull: Some(&a),
            tree: None,
            p: offset(),
            q: Q::from_scaled_axis(offset() * 2.5),
        };
        let cb = geometry::Collider {
            shape: &shb,
            hull: Some(&b),
            tree: None,
            p: offset() * 2.,
            q: Q::from_scaled_axis(offset() * 2.5),
        };
        let va = a
            .points
            .iter()
            .map(|&p| ca.p + ca.q * p)
            .collect::<Vec<_>>();
        let vb = b
            .points
            .iter()
            .map(|&p| cb.p + cb.q * p)
            .collect::<Vec<_>>();
        let interval = |p: &[V], axis: V| {
            p.iter()
                .map(|x| x.dot(axis))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
                    (lo.min(x), hi.max(x))
                })
        };
        let gap = |axis: V| {
            let (la, ha) = interval(&va, axis);
            let (lb, hb) = interval(&vb, axis);
            (la - hb).max(lb - ha)
        };
        let mut separated = a.faces.iter().any(|f| gap(ca.q * f.normal) > 0.)
            || b.faces.iter().any(|f| gap(cb.q * f.normal) > 0.);
        if !separated {
            separated = a.edges.iter().any(|u| {
                b.edges.iter().any(|v| {
                    let axis = (va[u.b] - va[u.a]).cross(vb[v.b] - vb[v.a]);
                    axis.length_squared() > 1e-14 && gap(axis) > 0.
                })
            });
            if separated {
                edge_rejects += 1
            }
        }
        for (x, y) in [(ca, cb), (cb, ca)] {
            let patch = geometry::contacts(x, y, 0.);
            assert_eq!(patch.contacts().is_empty(), separated, "trial {trial}");
            if !separated {
                hits += 1
            }
            for contact in patch.contacts() {
                for (collider, witness) in [
                    (x, contact.p + contact.n * (0.5 * contact.gap)),
                    (y, contact.on_b()),
                ] {
                    let local = collider.q.conjugate() * (witness - collider.p);
                    let hull = collider.hull.unwrap();
                    let side = hull
                        .faces
                        .iter()
                        .map(|f| f.normal.dot(local - hull.points[f.ring[0]]))
                        .fold(f64::NEG_INFINITY, f64::max);
                    assert!(
                        side.abs() < 1e-6,
                        "trial {trial} off-surface witness by {side}: {contact:?}"
                    );
                }
                assert!(
                    (contact.n.length() - 1.).abs() < 1e-6
                        && contact.p.is_finite()
                        && contact.gap <= 0.
                );
            }
        }
    }
    assert!(
        hits > 100 && edge_rejects > 10,
        "hits {hits}, edge-only separations {edge_rejects}"
    );
}

#[test]
fn largest_regular_prism_respects_topology_limit_and_collapses_diagonals() {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for height in [-0.25, 0.25] {
        for n in 0..32 {
            let rot = Q::from_rotation_z(f64::from(n) * std::f64::consts::TAU / 32.);
            vertices.push(arr(rot * V::X + V::Z * height));
        }
    }
    for i in 0..32 {
        let j = (i + 1) % 32;
        triangles.extend([[i, j, j + 32], [i, j + 32, i + 32]]);
        if i >= 2 {
            triangles.extend([[0, i, i - 1], [32, i + 31, i + 32]])
        }
    }
    let shape = Shape::Convex {
        vertices,
        triangles,
    };
    let h = prepare(&shape).unwrap().unwrap();
    assert_eq!(
        (
            h.points.len(),
            h.triangles.len(),
            h.faces.len(),
            h.edges.len()
        ),
        (64, 124, 34, 96)
    );
    let mut w = free();
    let q = Q::from_scaled_axis(dvec3(0.1, 0.2, -0.4));
    w.insert("section", &dynamic(shape), [0.; 3], quat_array(q))
        .unwrap();
    let axis = q * V::Z;
    let hits = ray(&w, arr(axis * 4.), arr(-axis));
    assert_eq!(hits.len(), 1);
    near(vec(hits[0].point), axis * 0.25, 1e-6);
    near(vec(hits[0].normal), axis, 1e-6);
}

#[test]
fn moving_spinning_casts_agree_both_ways_and_conservatively_cover_sampled_overlaps() {
    compare_casts(350);
}

#[test]
#[ignore = "extended seeded stress route"]
fn stress_convex_pairs() {
    compare_casts(50_000);
}

fn compare_casts(count: usize) {
    let sha = wedge();
    let targets = [
        wedge(),
        block([0.4, 0.1, 0.15]),
        Shape::Box {
            half_extents: [0.2, 0.4, 0.35],
        },
        Shape::Sphere { radius: 0.11 },
        Shape::Capsule {
            radius: 0.23,
            half_height: 0.6,
        },
    ];
    sample_casts(&sha, &targets, count, true)
}

fn sample_casts(source: &Shape, targets: &[Shape], count: usize, include_grazing: bool) {
    use geometry::{Collider, Motion};
    let first = prepare(source).unwrap();
    let hulls: Vec<_> = targets.iter().map(|s| prepare(s).unwrap()).collect();
    let mut state = 17539u32;
    let mut next = || {
        state = crate::mix(state);
        f64::from(state) / 2147483648. - 1.
    };
    let mut rand = || dvec3(next(), next(), next());
    let trials = if include_grazing {
        count.max(14200)
    } else {
        count
    };
    for i in 0..trials {
        let j = i % targets.len();
        let a = Motion {
            collider: Collider {
                shape: source,
                tree: None,
                hull: first.as_deref(),
                p: rand() + V::X * (-5.),
                q: Q::from_scaled_axis(rand()),
            },
            travel: V::X * 10.,
            spin: rand() * 1.7,
            center: rand() * 0.4,
        };
        let b = Motion {
            collider: Collider {
                shape: &targets[j],
                tree: None,
                hull: hulls[j].as_deref(),
                p: rand() * 0.5,
                q: Q::from_scaled_axis(rand()),
            },
            travel: rand(),
            spin: rand(),
            center: V::ZERO,
        };
        // Retain two long-tailed grazing cases without running the complete stress route.
        if i >= count && !matches!(i, 833 | 14199) {
            continue;
        }
        let front = geometry::cast(a, b, |_| true);
        let back = geometry::cast(b, a, |_| true);
        assert_eq!(
            front.is_some(),
            back.is_some(),
            "trial {i} {front:?} vs {back:?}"
        );
        if let (Some(x), Some(y)) = (front, back) {
            assert!(
                (x.fraction - y.fraction).abs() < 1e-5,
                "trial {i} {front:?} vs {back:?}"
            );
            assert!(x.contact.n.dot(y.contact.n) < -0.999, "trial {i}");
            assert!(
                geometry::contacts(a.at(x.fraction), b.at(x.fraction), 1e-5)
                    .deepest()
                    .is_some(),
                "trial {i}"
            );
        }
        for step in 0..=48 {
            let t = f64::from(step) / 48.;
            if geometry::contacts(a.at(t), b.at(t), 0.).deepest().is_some() {
                assert!(
                    front.is_some_and(|h| h.fraction <= t + 1e-6),
                    "missed trial {i} at {t} {front:?}"
                );
                break;
            }
        }
    }
}
#[path = "compound_tests.rs"]
mod compound_tests;
