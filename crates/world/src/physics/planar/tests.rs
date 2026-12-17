use super::*;
use serde_json::json;

fn world(plane: Plane) -> Physics {
    Physics::new(PhysicsConfig {
        plane: Some(plane),
        ..Default::default()
    })
    .unwrap()
}
fn box_body(kind: BodyKind, half_extents: [f32; 3]) -> Body {
    Body {
        kind,
        shape: Shape::Box { half_extents },
        ..Default::default()
    }
}
fn disk(kind: BodyKind, radius: f32) -> Body {
    Body {
        kind,
        shape: Shape::Sphere { radius },
        ..Default::default()
    }
}
fn put(w: &mut Physics, id: &str, b: Body, p: [f32; 3]) {
    w.insert(id, &b, p, IDENTITY).unwrap();
}
fn close(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() < tol, "{a} differs from {b}");
}
fn assert_flat(w: &Physics) {
    w.validate().unwrap();
    let plane = w.config().plane.unwrap();
    for (_, p) in w.poses() {
        assert_eq!(p.velocity[plane.depth()], 0.);
        assert_eq!(plane.project(vec(p.angular_velocity)), V::ZERO);
        assert!(plane.rotation(p.rotation).is_ok());
    }
    for event in w.events() {
        assert_eq!(event.normal[plane.depth()], 0.);
        assert_eq!(event.point[plane.depth()], 0.);
    }
}

#[test]
fn disk_and_boxes_settle_on_an_independent_side_view_floor() {
    let mut w = world(Plane::Xy);
    let t = Terrain {
        elevation: 5.,
        ..Default::default()
    };
    put(
        &mut w,
        "ledge",
        box_body(BodyKind::Static, [8., 0.2, 0.01]),
        [0., -0.2, -45.],
    );
    put(&mut w, "ball", disk(BodyKind::Dynamic, 0.5), [-3., 2., 60.]);
    for (id, y, z) in [("a", 0.75, -20.), ("b", 2., 4.), ("c", 3.25, 10.)] {
        put(
            &mut w,
            id,
            box_body(BodyKind::Dynamic, [0.55, 0.5, 0.001]),
            [1., y, z],
        );
    }
    for _ in 0..400 {
        w.step(&t, 0.).unwrap();
        assert_flat(&w);
    }
    for (id, y, z) in [
        ("ball", 0.5, 60.),
        ("a", 0.5, -20.),
        ("b", 1.5, 4.),
        ("c", 2.5, 10.),
    ] {
        let p = w.pose(id).unwrap();
        close(p.translation[1], y, 0.001);
        assert_eq!(p.translation[2], z);
        assert!(p.sleeping && p.grounded, "{id} {p:?}");
    }
    assert_eq!(w.pose("c").unwrap().support.as_deref(), Some("b"));
    assert_eq!(w.events().len(), 4);
    assert!(w.events().iter().all(|c| c.phase == ContactPhase::Stay));
}

#[test]
fn orthographic_queries_ignore_draw_depth_and_respect_masks_and_index() {
    for plane in [Plane::Xy, Plane::Xz] {
        let mut w = world(plane);
        let t = Terrain::default();
        let depth = plane.normal();
        let up = plane.upright();
        let mut half = [0.5; 3];
        half[plane.depth()] = 0.001;
        put(
            &mut w,
            "box",
            box_body(BodyKind::Static, half),
            arr(depth * 43.),
        );
        put(
            &mut w,
            "disk",
            Body {
                layer: 4,
                ..disk(BodyKind::Static, 0.35)
            },
            arr(depth * 73. + V::X * 2.),
        );
        put(
            &mut w,
            "capsule",
            Body {
                kind: BodyKind::Static,
                shape: Shape::Capsule {
                    half_height: 0.7,
                    radius: 0.25,
                },
                ..Default::default()
            },
            arr(depth * -65. + V::X * 4.),
        );
        let from = arr(depth * 25. + V::X * -3.);
        let ray = PhysicsQuery::Ray {
            origin: from,
            direction: [1., 0., 0.],
            distance: 10.,
            filter: QueryFilter::default(),
        };
        let hits = w.query(&t, &ray).unwrap();
        assert_eq!(hits, w.query_index().query(&t, &ray).unwrap());
        assert_eq!(
            hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["box", "disk", "capsule"]
        );
        for (i, d) in [2.5, 4.65, 6.75].into_iter().enumerate() {
            close(hits[i].distance, d, 0.0001);
            assert_eq!(hits[i].normal, [-1., 0., 0.]);
            close(hits[i].point[0], d - 3., 0.0001);
        }
        let filtered = QueryFilter {
            mask: 1,
            ..Default::default()
        };
        for shape in [
            Shape::Sphere { radius: 0.1 },
            Shape::Box {
                half_extents: [0.1; 3],
            },
            Shape::Capsule {
                half_height: 0.35,
                radius: 0.1,
            },
        ] {
            let sweep = PhysicsQuery::Sweep {
                shape: shape.clone(),
                translation: from,
                rotation: IDENTITY,
                displacement: [10., 0., 0.],
                filter: filtered.clone(),
            };
            let hits = w.query_index().query(&t, &sweep).unwrap();
            assert_eq!(hits.len(), 2);
            close(hits[0].distance, 2.4, 0.0001);
            close(hits[1].distance, 6.65, 0.0001);
            let overlap = PhysicsQuery::Overlap {
                shape,
                translation: arr(depth * 10. + up * 0.8 + V::X * 4.),
                rotation: IDENTITY,
                filter: filtered.clone(),
            };
            let hit = w.query(&t, &overlap).unwrap().remove(0);
            assert_eq!(hit.id, "capsule");
            assert!(hit.penetration > 0.1);
        }
    }
}

#[test]
fn fast_top_down_puck_triggers_sensor_and_reflects_without_cross_plane_drift() {
    let mut w = world(Plane::Xz);
    put(
        &mut w,
        "rail",
        box_body(BodyKind::Static, [0.01, 0.01, 2.]),
        [1., 30., 0.],
    );
    put(
        &mut w,
        "gate",
        Body {
            sensor: true,
            ..box_body(BodyKind::Static, [0.01, 0.01, 1.])
        },
        [-1., -20., 0.],
    );
    put(
        &mut w,
        "puck",
        Body {
            velocity: [300., 0., 0.],
            ccd: true,
            restitution: 1.,
            ..disk(BodyKind::Dynamic, 0.1)
        },
        [-2., 8., 0.],
    );
    let t = Terrain::default();
    w.step(&t, 0.).unwrap();
    assert_flat(&w);
    let pose = w.pose("puck").unwrap();
    assert!(pose.velocity[0] < -299.99);
    close(pose.translation[0], -1.22, 0.002);
    assert!(!pose.grounded);
    assert_eq!(pose.translation[1], 8.);
    assert!(
        w.events()
            .iter()
            .any(|e| e.sensor && e.a == "gate" && e.impulse == 0.)
    );
    assert!(
        w.events()
            .iter()
            .any(|e| e.b == "rail" && e.impulse > 599.99)
    );
    w.step(&t, 0.).unwrap();
    assert!(w.events().iter().all(|e| e.phase == ContactPhase::End));
}

#[test]
fn top_down_controller_slides_along_rotated_rectangles_and_preserves_depth() {
    let mut w = world(Plane::Xz);
    let t = Terrain::default();
    let yaw = Q::from_rotation_y(std::f64::consts::FRAC_PI_4);
    let q = yaw.to_array().map(|v| v as f32);
    w.insert(
        "wall",
        &box_body(BodyKind::Static, [0.05, 0.001, 6.]),
        [0., -33., 0.],
        q,
    )
    .unwrap();
    put(
        &mut w,
        "player",
        disk(BodyKind::Kinematic, 0.25),
        arr(yaw * (V::X * -2.) + V::Y * 9.),
    );
    let forward = yaw * dvec3(3., 0., 1.);
    let m = CharacterMove {
        displacement: arr(forward),
        ..Default::default()
    };
    let plan = w.move_and_slide(&t, "player", &m).unwrap();
    assert!(plan.blocked && !plan.grounded && !plan.stepped);
    assert_eq!(plan.hits[0].id, "wall");
    w.apply("player", BodyAction::MoveAndSlide(m)).unwrap();
    w.step(&t, 0.).unwrap();
    assert_flat(&w);
    let actual = w.pose("player").unwrap();
    assert_eq!(actual.movement.as_ref(), Some(&plan));
    let local = yaw.conjugate() * vec(actual.translation);
    assert!(
        (local.x + 0.30).abs() < 0.001 && (local.z - 1.).abs() < 0.001,
        "{local:?}"
    );
    assert_eq!(actual.translation[1], 9.);
}

#[test]
fn side_view_controller_inherits_a_platform_walks_a_stair_and_can_jump() {
    let mut w = world(Plane::Xy);
    let t = Terrain::default();
    put(
        &mut w,
        "deck",
        box_body(BodyKind::Kinematic, [3., 0.25, 0.1]),
        [0., -0.25, 55.],
    );
    put(
        &mut w,
        "step",
        box_body(BodyKind::Static, [0.5, 0.09, 0.01]),
        [1., 0.09, -50.],
    );
    put(
        &mut w,
        "player",
        Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule {
                radius: 0.3,
                half_height: 0.6,
            },
            ..Default::default()
        },
        [-1., 0.9, 2.],
    );
    let step = |w: &mut Physics, dx, dy| {
        let m = CharacterMove {
            displacement: [dx, dy, 0.],
            snap_distance: 0.335,
            ..Default::default()
        };
        w.apply("player", BodyAction::MoveAndSlide(m)).unwrap();
        w.step(&t, 0.).unwrap();
        assert_flat(w);
        w.pose("player").unwrap().movement.clone().unwrap()
    };
    w.apply(
        "deck",
        BodyAction::KinematicTarget {
            translation: [0.25, -0.25, 55.],
            rotation: IDENTITY,
        },
    )
    .unwrap();
    let carry = step(&mut w, 0., 0.);
    assert_eq!(carry.support.as_deref(), Some("deck"));
    close(carry.translation[0], -0.75, 0.0002);
    let mut saw_step = false;
    for _ in 0..32 {
        let result = step(&mut w, 0.05, 0.);
        assert!(result.grounded, "{result:?}");
        saw_step |= result.stepped;
    }
    let pose = w.pose("player").unwrap();
    assert!(saw_step);
    assert_eq!(pose.support.as_deref(), Some("step"));
    close(pose.translation[1], 1.08, 0.001);
    let rising = step(&mut w, 0.03, 0.2);
    assert!(!rising.grounded);
    assert_eq!(rising.translation[2], 2.);
}

#[test]
fn thin_sprites_use_area_moments_for_torque_and_off_centre_impulses() {
    for plane in [Plane::Xy, Plane::Xz] {
        let mut w = world(plane);
        let mut h = [1.; 3];
        h[plane.depth()] = 0.005;
        put(
            &mut w,
            "tile",
            Body {
                mass: 3.,
                ..box_body(BodyKind::Dynamic, h)
            },
            [0.; 3],
        );
        put(
            &mut w,
            "orb",
            Body {
                mass: 2.,
                ..disk(BodyKind::Dynamic, 0.5)
            },
            [4., 0., 0.],
        );
        let n = plane.normal();
        let point = plane.upright() * 2. + n * 37.;
        w.apply(
            "tile",
            BodyAction::ImpulseAt {
                impulse: [1., 0., 0.],
                point: arr(point),
            },
        )
        .unwrap();
        // I = 2 kg m². The hidden coordinate contributes no lever arm.
        assert_eq!(w.pose("tile").unwrap().angular_velocity, arr(-n));
        close(w.pose("tile").unwrap().velocity[0], 1. / 3., 0.00001);
        w.apply("orb", BodyAction::AngularImpulse(arr(n))).unwrap();
        assert_eq!(w.pose("orb").unwrap().angular_velocity, arr(4. * n));
        w.apply(
            "tile",
            BodyAction::ForceAt {
                force: [-60., 0., 0.],
                point: arr(point),
            },
        )
        .unwrap();
        w.step(&Terrain::default(), 0.).unwrap();
        assert_flat(&w);
        close(w.pose("tile").unwrap().velocity[0], 0., 0.000001);
        close(
            w.pose("tile").unwrap().angular_velocity[plane.depth()],
            0.,
            0.000001,
        );
    }
}

#[test]
fn side_view_motor_and_top_down_pin_preserve_anchor_and_snapshot() {
    for plane in [Plane::Xy, Plane::Xz] {
        let n = arr(plane.normal());
        let joint: Joint = serde_json::from_value(json!({
            "a":"arm","b":"pivot","anchorA":[-1,0,0],
            "kind":{"type":"hinge","axisA":n,"axisB":n,"motorSpeed":2.0,"maxTorque":35.0}
        }))
        .unwrap();
        let mut w = Physics::new(PhysicsConfig {
            plane: Some(plane),
            joints: vec![joint],
            ..Default::default()
        })
        .unwrap();
        put(
            &mut w,
            "pivot",
            disk(BodyKind::Static, 0.1),
            arr(plane.normal() * 20.),
        );
        put(
            &mut w,
            "arm",
            box_body(BodyKind::Dynamic, [1., 0.1, 0.1]),
            [1., 0., 0.],
        );
        w.validate().unwrap();
        let t = Terrain::default();
        for _ in 0..67 {
            w.step(&t, 0.).unwrap();
        }
        let mut replay: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
        for _ in 0..180 {
            w.step(&t, 0.).unwrap();
            replay.step(&t, 0.).unwrap();
            assert_eq!(w, replay);
            assert_flat(&w);
            let a = w.pose("arm").unwrap();
            let anchor = vec(a.translation) - quat(a.rotation) * V::X;
            assert!(anchor.length() < 0.0001, "{anchor}");
            close(a.angular_velocity[plane.depth()], 2., 0.01);
        }
    }
}

#[test]
fn invalid_cross_plane_motion_or_checkpoint_is_rejected_atomically() {
    let mut w = world(Plane::Xy);
    put(
        &mut w,
        "box",
        box_body(BodyKind::Dynamic, [0.1; 3]),
        [0.; 3],
    );
    let initial = w.clone();
    for bad in [
        BodyAction::Velocity([0., 0., 1.]),
        BodyAction::Impulse([1., 1., 1.]),
        BodyAction::Torque([1., 0., 0.]),
        BodyAction::Rotation([0., 1., 0., 0.]),
    ] {
        assert!(w.apply("box", bad).is_err());
        assert_eq!(initial, w);
    }
    let mut record = serde_json::to_value(&w).unwrap();
    record["bodies"]["box"]["pose"]["angularVelocity"] = json!([1, 0, 0]);
    assert!(serde_json::from_value::<Physics>(record).is_err());
    let mesh = Shape::Mesh {
        vertices: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        triangles: vec![[0, 1, 2]],
    };
    let bad = Body {
        shape: mesh,
        kind: BodyKind::Static,
        ..Default::default()
    };
    assert!(w.insert("mesh", &bad, [0.; 3], IDENTITY).is_err());
    let projection = PhysicsQuery::Ray {
        origin: [0.; 3],
        direction: [0., 0., 1.],
        distance: 5.,
        filter: Default::default(),
    };
    assert!(w.query(&Terrain::default(), &projection).is_err());
    assert_eq!(w, initial);
}

#[test]
fn top_down_default_gravity_never_wakes_a_stationary_disk() {
    let mut w = world(Plane::Xz);
    put(&mut w, "disk", disk(BodyKind::Dynamic, 0.5), [0., 3., 0.]);
    let t = Terrain::default();
    for _ in 0..SLEEP_TICKS {
        w.step(&t, 0.).unwrap();
    }
    assert!(w.pose("disk").unwrap().sleeping);
    let sleeping = w.clone();
    for _ in 0..60 {
        w.step(&t, 0.).unwrap();
    }
    assert_eq!(sleeping, w);
}

#[test]
fn fast_rotation_senses_a_thin_edge_between_fixed_ticks() {
    let mut w = Physics::new(PhysicsConfig {
        plane: Some(Plane::Xz),
        substeps: 1,
        ..Default::default()
    })
    .unwrap();
    let t = Terrain::default();
    put(
        &mut w,
        "arm",
        Body {
            ccd: true,
            angular_velocity: [0., std::f32::consts::FRAC_PI_2 * 60., 0.],
            ..box_body(BodyKind::Kinematic, [12., 0.001, 0.02])
        },
        [0., -5., 0.],
    );
    put(
        &mut w,
        "switch",
        Body {
            sensor: true,
            ..disk(BodyKind::Static, 0.02)
        },
        [0.25, 50., -0.25],
    );
    w.step(&t, 0.).unwrap();
    assert_flat(&w);
    assert!(w.events().iter().any(|e| e.b == "switch" && e.sensor));
    w.apply("arm", BodyAction::AngularVelocity([0.; 3]))
        .unwrap();
    w.step(&t, 0.).unwrap();
    assert_eq!(w.events()[0].phase, ContactPhase::End);
}

#[test]
fn rotating_a_sprite_and_its_target_changes_query_extent_in_both_planes() {
    for plane in [Plane::Xy, Plane::Xz] {
        let mut w = world(plane);
        let t = Terrain::default();
        let q = Q::from_scaled_axis(plane.normal() * std::f64::consts::FRAC_PI_2)
            .to_array()
            .map(|x| x as f32);
        w.insert(
            "upright",
            &Body {
                kind: BodyKind::Static,
                shape: Shape::Capsule {
                    radius: 0.25,
                    half_height: 1.,
                },
                ..Default::default()
            },
            [0.; 3],
            q,
        )
        .unwrap();
        let shape = Shape::Box {
            half_extents: [0.2, 1., 1.],
        };
        let from = arr(plane.normal() * 250. - V::X * 4.);
        let hits = w
            .query(
                &t,
                &PhysicsQuery::Sweep {
                    shape,
                    translation: from,
                    rotation: q,
                    displacement: [10., 0., 0.],
                    filter: Default::default(),
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        close(hits[0].distance, 1.75, 0.0001);
        close(hits[0].point[0], -1.25, 0.0001);
    }
}

#[test]
fn seeded_convex_sweeps_match_reverse_motion_and_cover_sampled_penetrations() {
    // Reversing relative translation leaves entry time unchanged. Compare
    // the exact casts to a separately sampled oracle as well, including
    // point-like stadiums and nearly parallel chords.
    let mut seed = 918723u32;
    let mut unit = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed >> 8) / 16777216.
    };
    let t = Terrain::default();
    let mut overlaps = 0;
    let shape = |k: usize, u: f64, v: f64| {
        let x = (0.035 + 0.55 * u) as f32;
        let y = (0.05 + 0.95 * v) as f32;
        match k % 3 {
            0 => Shape::Sphere { radius: x },
            1 => Shape::Capsule {
                radius: x,
                half_height: if u < 0.18 { 0. } else { y },
            },
            _ => Shape::Box {
                half_extents: [x, y, y * 0.73],
            },
        }
    };
    for k in 0..300 {
        let plane = if k % 2 == 0 { Plane::Xy } else { Plane::Xz };
        let source = shape(k, unit(), unit());
        let target = shape(k / 3, unit(), unit());
        let n = plane.normal();
        let u = plane.upright();
        let q = |x| Q::from_scaled_axis(n * x).to_array().map(|v| v as f32);
        let a = q(unit() * 6.);
        let b = q(unit() * 6.);
        let origin = V::X * -2.5 + u * (unit() * 5. - 2.5) + n * 90.;
        let other = u * (unit() * 2. - 1.) - n * 40.;
        let travel = V::X * 5. + u * (unit() * 3. - 1.5);
        let stationary = |at: V, shape: Shape, rotation| {
            let mut w = world(plane);
            let body = Body {
                kind: BodyKind::Static,
                shape,
                ..Default::default()
            };
            w.insert("surface", &body, arr(at), rotation).unwrap();
            w
        };
        let sweep = |w: &Physics, at, shape, rotation, d| {
            let request = PhysicsQuery::Sweep {
                shape,
                translation: arr(at),
                rotation,
                displacement: arr(d),
                filter: Default::default(),
            };
            w.query(&t, &request).unwrap().first().cloned()
        };
        let world_b = stationary(other, target.clone(), b);
        let world_a = stationary(origin, source.clone(), a);
        let forward = sweep(&world_b, origin, source.clone(), a, travel);
        let reverse = sweep(&world_a, other, target.clone(), b, -travel);
        assert_eq!(forward.is_some(), reverse.is_some(), "case {k}");
        if let Some(h) = &forward {
            close(h.fraction, reverse.unwrap().fraction, 0.00001);
            assert_eq!(h.normal[plane.depth()], 0.);
        }
        for step in 0..=72 {
            let f = f64::from(step) / 72.;
            let test = PhysicsQuery::Overlap {
                shape: source.clone(),
                translation: arr(origin + travel * f),
                rotation: a,
                filter: Default::default(),
            };
            let hits = world_b.query(&t, &test).unwrap();
            if !hits.is_empty() {
                overlaps += 1;
                let entry = forward
                    .as_ref()
                    .unwrap_or_else(|| panic!("missed case {k} at {f}"));
                assert!(f64::from(entry.fraction) <= f + 0.00001, "late case {k}");
                break;
            }
        }
    }
    assert!(overlaps > 70);
}
