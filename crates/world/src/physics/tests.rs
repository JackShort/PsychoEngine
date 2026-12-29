use super::*;
use crate::{Landform, Terrain};

fn void() -> Terrain {
    Terrain {
        form: Landform::Void,
        ..Default::default()
    }
}
fn sphere(radius: f32) -> Shape {
    Shape::Sphere { radius }
}
fn cube(x: f32, y: f32, z: f32) -> Shape {
    Shape::Box {
        half_extents: [x, y, z],
    }
}
fn capsule(radius: f32, half_height: f32) -> Shape {
    Shape::Capsule {
        radius,
        half_height,
    }
}
fn body(shape: Shape) -> Body {
    Body {
        shape,
        ..Default::default()
    }
}
fn solid(shape: Shape) -> Body {
    Body {
        kind: BodyKind::Static,
        ..body(shape)
    }
}
fn mesh() -> Shape {
    Shape::Mesh {
        vertices: vec![[-2., 0., -2.], [2., 0., -2.], [2., 0., 2.], [-2., 0., 2.]],
        triangles: vec![[0, 1, 2], [2, 3, 0]],
    }
}
fn put(w: &mut Physics, id: &str, b: Body, p: [f32; 3]) {
    w.insert(id, &b, p, IDENTITY).unwrap();
}
/// The contact thread count is set for the whole process. Tests that set it
/// take turns, so each one runs at the counts it names.
static THREAD_COUNT: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn thread_turn() -> std::sync::MutexGuard<'static, ()> {
    THREAD_COUNT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
fn near(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() <= tol, "{a} != {b} (tolerance {tol})");
}
fn q_y(angle: f64) -> [f32; 4] {
    Q::from_rotation_y(angle).to_array().map(|v| v as f32)
}
fn ray(origin: [f32; 3], direction: [f32; 3]) -> PhysicsQuery {
    PhysicsQuery::Ray {
        origin,
        direction,
        distance: 100.,
        filter: QueryFilter::default(),
    }
}

#[test]
fn queries_report_actual_surface_points_and_stable_ids() {
    let mut w = Physics::default();
    put(&mut w, "c", solid(capsule(0.25, 0.75)), [0., 4., 0.]);
    put(&mut w, "b", solid(cube(1., 1., 1.)), [0., 4., 0.]);
    put(&mut w, "a", solid(sphere(1.)), [0., 4., 0.]);
    put(&mut w, "mesh", solid(mesh()), [0., 1., 0.]);
    let hits = w
        .query(&Terrain::default(), &ray([0., 10., 0.], [0., -2., 0.]))
        .unwrap();
    assert_eq!(
        hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["a", "b", "c", "mesh", GROUND_ID]
    );
    for (h, y) in hits.iter().zip([5., 5., 5., 1., 0.]) {
        near(h.distance, 10. - y, 0.0001);
        near(h.point[1], y, 0.0001);
        near(h.normal[1], 1., 0.0001);
    }
    let from_below = w.query(&void(), &ray([0., -3., 0.], [0., 1., 0.])).unwrap();
    near(from_below[0].normal[1], -1., 0.0001);
    near(from_below[0].distance, 4., 0.0001);
    // On an edge the normal is that of the face the ray comes in through,
    // never of the side it runs along.
    for angle in [0., 0.4] {
        let mut w = Physics::default();
        w.insert("box", &solid(cube(1., 2., 3.)), [0.; 3], q_y(angle)).unwrap();
        let turn = Q::from_rotation_y(angle);
        for (from, to) in [([1., 5., 0.5], [0., -1., 0.]), ([-1., -5., 3.], [0., 1., 0.]), ([5., 2., 0.], [-1., 0., 0.]), ([1., 2., -9.], [0., 0., 1.])] {
            let place = |v: [f64; 3]| (turn * V::from_array(v)).to_array().map(|v| v as f32);
            for hit in w.query(&void(), &ray(place(from), place(to))).unwrap() {
                let facing = V::from_array(hit.normal.map(f64::from)).dot(turn * V::from_array(to));
                assert!(facing < -0.999, "{angle} {from:?} {to:?} {hit:?}");
            }
        }
    }
}

#[test]
fn oriented_box_sweeps_and_layer_filter() {
    let mut w = Physics::default();
    let q = q_y(std::f64::consts::FRAC_PI_4);
    w.insert("wall", &solid(cube(0.1, 1., 3.)), [0.; 3], q)
        .unwrap();
    put(
        &mut w,
        "sensor",
        Body {
            sensor: true,
            ..solid(sphere(0.5))
        },
        [-2., 0., 0.],
    );
    put(
        &mut w,
        "masked",
        Body {
            layer: 2,
            mask: 2,
            ..solid(sphere(0.5))
        },
        [-3., 0., 0.],
    );
    let query = |sensors| PhysicsQuery::Sweep {
        shape: sphere(0.2),
        translation: [-5., 0., 0.],
        rotation: IDENTITY,
        displacement: [10., 0., 0.],
        filter: QueryFilter {
            layer: 1,
            mask: 1,
            sensors,
            ..Default::default()
        },
    };
    let hits = w.query(&void(), &query(false)).unwrap();
    assert_eq!(hits.len(), 1);
    near(hits[0].distance, 5. - 0.3 * 2f32.sqrt(), 0.0001);
    near(hits[0].normal[0], -0.5f32.sqrt(), 0.0001);
    near(hits[0].normal[2], 0.5f32.sqrt(), 0.0001);
    let both = w.query(&void(), &query(true)).unwrap();
    assert_eq!(both[0].id, "sensor");
    assert_eq!(both.len(), 2);
}

#[test]
fn all_convex_pair_casts_and_overlaps() {
    let shapes = vec![sphere(0.4), capsule(0.4, 0.6), cube(0.4, 0.8, 0.2)];
    for a in &shapes {
        for b in &shapes {
            let mut w = Physics::default();
            put(&mut w, "b", solid(b.clone()), [0.; 3]);
            let q = PhysicsQuery::Sweep {
                shape: a.clone(),
                rotation: IDENTITY,
                translation: [-5., 0., 0.],
                displacement: [10., 0., 0.],
                filter: QueryFilter::default(),
            };
            let hits = w.query(&void(), &q).unwrap();
            assert_eq!(hits.len(), 1, "{a:?}/{b:?}");
            near(hits[0].distance, 4.2, 0.0001);
            near(hits[0].point[0], -0.4, 0.0001);
            near(hits[0].normal[0], -1., 0.0001);
            let over = PhysicsQuery::Overlap {
                shape: a.clone(),
                translation: [0.7, 0., 0.],
                rotation: IDENTITY,
                filter: QueryFilter::default(),
            };
            let h = w.query(&void(), &over).unwrap();
            assert_eq!(h.len(), 1);
            near(h[0].penetration, 0.1, 0.0001);
            near(h[0].normal[0], 1., 0.0001);
        }
    }
}

#[test]
fn serialized_api_and_atomic_input_rejection() {
    let b:Body=serde_json::from_str(r#"{"shape":{"type":"capsule","halfHeight":0.6,"radius":0.25},"linearDamping":0.2,"gravityScale":0.0}"#).unwrap();
    assert_eq!(b.shape, capsule(0.25, 0.6));
    let mut w = Physics::default();
    put(&mut w, "p", b, [0.; 3]);
    for action in [
        BodyAction::Velocity([f32::NAN, 0., 0.]),
        BodyAction::Rotation([0.; 4]),
        BodyAction::Velocity([1.0e8, 0., 0.]),
        BodyAction::Impulse([f32::INFINITY, 0., 0.]),
        BodyAction::KinematicTarget {
            translation: [1.; 3],
            rotation: IDENTITY,
        },
    ] {
        let before = w.clone();
        assert!(w.apply("p", action).is_err());
        assert_eq!(w, before);
    }
    let action: BodyAction =
        serde_json::from_str(r#"{"type":"impulseAt","value":{"point":[0,1,0],"impulse":[1,0,0]}}"#)
            .unwrap();
    w.apply("p", action).unwrap();
    assert_eq!(w.pose("p").unwrap().velocity, [1., 0., 0.]);
    assert!(w.pose("p").unwrap().angular_velocity[2] < 0.);
    let query: PhysicsQuery = serde_json::from_str(
        r#"{"type":"overlap","translation":[0,0,0],"shape":{"type":"sphere","radius":0.3}}"#,
    )
    .unwrap();
    assert_eq!(w.query(&void(), &query).unwrap().len(), 1);
    let bytes = serde_json::to_vec(&w).unwrap();
    assert_eq!(w, serde_json::from_slice::<Physics>(&bytes).unwrap());
}

fn run(w: &mut Physics, t: &Terrain, steps: usize) {
    for i in 0..steps {
        w.step(t, 0.).unwrap_or_else(|e| panic!("tick {i}: {e}"));
        w.validate().unwrap();
    }
}
fn free() -> Physics {
    Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn fixed_tick_gravity_and_one_shot_forces() {
    let mut w = Physics::default();
    put(
        &mut w,
        "ball",
        Body {
            mass: 2.,
            velocity: [1., 0., 0.],
            ..body(sphere(0.2))
        },
        [0., 10., 0.],
    );
    w.apply("ball", BodyAction::Force([120., 0., 0.])).unwrap();
    run(&mut w, &void(), 60);
    let p = w.pose("ball").unwrap();
    near(p.translation[0], 2. - 1. / 120., 0.0001);
    near(p.translation[1], 10. - 9.81 / 2., 0.0001);
    near(p.velocity[0], 2., 0.0001);
    near(p.velocity[1], -9.81, 0.0001);
    assert!(!p.grounded);
}

#[test]
fn resting_bodies_sleep_and_wake() {
    let mut w = Physics::default();
    put(&mut w, "ball", body(sphere(0.15)), [0., 3., 0.]);
    put(&mut w, "crate", body(cube(0.25, 0.4, 0.3)), [2., 3., 0.]);
    put(&mut w, "capsule", body(capsule(0.3, 0.4)), [4., 3., 0.]);
    run(&mut w, &Terrain::default(), 180);
    for (id, y) in [("ball", 0.15), ("crate", 0.4), ("capsule", 0.7)] {
        let p = w.pose(id).unwrap();
        assert!(p.grounded && p.sleeping, "{id}: {p:?}");
        near(p.translation[1], y, 0.001);
        assert_eq!(p.support.as_deref(), Some(GROUND_ID));
    }
    assert_eq!(w.events().len(), 3);
    assert!(w.events().iter().all(|e| e.phase == ContactPhase::Stay));
    w.apply("ball", BodyAction::Impulse([0., 4., 0.])).unwrap();
    run(&mut w, &Terrain::default(), 2);
    assert!(
        w.events()
            .iter()
            .any(|e| e.a == "ball" && e.phase == ContactPhase::End)
    );
    let p = w.pose("ball").unwrap();
    assert!(!p.grounded && !p.sleeping && p.velocity[1] > 3.);
}

#[test]
fn ccd_reflects_and_observes_only_traversed_sensors() {
    let mut w = free();
    let b = Body {
        ccd: true,
        restitution: 1.,
        velocity: [1200., 0., 0.],
        ..body(sphere(0.02))
    };
    put(&mut w, "ball", b, [-3., 0., 0.]);
    for (id, x) in [("gate", -1.), ("behind", 1.)] {
        put(
            &mut w,
            id,
            Body {
                sensor: true,
                ..solid(cube(0.002, 1., 1.))
            },
            [x, 0., 0.],
        );
    }
    put(&mut w, "pane", solid(cube(0.001, 1., 1.)), [0.; 3]);
    run(&mut w, &void(), 1);
    let p = w.pose("ball").unwrap();
    near(p.velocity[0], -1200., 0.001);
    near(p.translation[0], -17.042, 0.001);
    assert_eq!(w.events().len(), 2, "{:?}", w.events());
    let gate = w.events().iter().find(|e| e.b == "gate").unwrap();
    assert!(gate.sensor && gate.phase == ContactPhase::Begin && gate.impulse == 0.);
    let pane = w.events().iter().find(|e| e.b == "pane").unwrap();
    near(pane.impulse, 2400., 0.001);
    near(pane.normal[0], -1., 0.0001);
    run(&mut w, &void(), 1);
    assert!(w.events().iter().all(|e| e.phase == ContactPhase::End));
    run(&mut w, &void(), 1);
    assert!(w.events().is_empty());
}

#[test]
fn two_fast_dynamic_bodies_exchange_momentum() {
    let mut w = free();
    for (id, sign) in [("a", -1.), ("b", 1.)] {
        put(
            &mut w,
            id,
            Body {
                ccd: true,
                restitution: 1.,
                velocity: [-sign * 300., 0., 0.],
                ..body(sphere(0.1))
            },
            [sign, 0., 0.],
        );
    }
    run(&mut w, &void(), 1);
    for (id, sign) in [("a", -1.), ("b", 1.)] {
        let p = w.pose(id).unwrap();
        near(p.translation[0], sign * 4.2, 0.0001);
        near(p.velocity[0], sign * 300., 0.0001);
    }
}

#[test]
fn ccd_grazing_asymmetric_rotation_does_not_exhaust_impact_budget() {
    let terrain = void();
    let convex_aabb = |min: [f32; 3], max: [f32; 3]| Shape::Convex {
        vertices: vec![
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ],
        triangles: vec![
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7],
            [0, 1, 5], [0, 5, 4], [3, 7, 6], [3, 6, 2],
            [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5],
        ],
    };

    let q_raw = (Q::from_rotation_x(-0.1) * Q::from_rotation_z(-0.1))
        .to_array()
        .map(|v| v as f32);
    let q = quat(q_raw);
    let h = dvec3(0.5, 0.25, 0.05);
    let r = q * dvec3(h.x, -h.y, -h.z);

    // 1. Single asymmetric convex hull: torque-free Euler precession leaves a
    //    sub-SLOP positive gap (> CAST_EPS) right after the grazing impact
    //    solve. Before the recast allowance fix, this exhausted
    //    MAX_ISLAND_IMPACTS ("Physics CCD impact budget exceeded") on tick 1.
    for (wb, gap0) in [
        (dvec3(20.0, -50.0, 0.0), 5.0e-7_f64),
        (dvec3(40.0, -74.0, 0.0), 1.0e-6_f64),
    ] {
        let mut w = Physics::new(PhysicsConfig {
            gravity: [0.0, 0.0, 0.0],
            ..Default::default()
        })
        .unwrap();
        put(&mut w, "floor", solid(cube(50., 0.5, 50.)), [0., -0.5, 0.]);
        let w_world = q * wb;
        let v_corner_y = w_world.cross(r).y;
        let y0 = (-r.y + gap0) as f32;
        let shard = Body {
            ccd: true,
            restitution: 0.0,
            friction: 0.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            terrain: false,
            velocity: [20.0, (-v_corner_y - 0.002) as f32, 0.0],
            angular_velocity: w_world.to_array().map(|v| v as f32),
            ..body(convex_aabb([-0.5, -0.25, -0.05], [0.5, 0.25, 0.05]))
        };
        w.insert("shard", &shard, [0., y0, 0.], q_raw).unwrap();
        for tick in 1..=10u32 {
            w.step_at(&terrain, 0.0, tick)
                .unwrap_or_else(|e| panic!("convex wb={wb:?} gap0={gap0} tick {tick} failed: {e}"));
        }
        let pose = w.pose("shard").unwrap();
        assert!(
            pose.translation[0] > 3.0 && pose.translation[1] > 0.0,
            "grazing convex shard stalled or tunneled: {pose:?}"
        );
    }

    // 2. Compound-vs-compound grazing recast + non-grazing genuine impact:
    //    Partition the same asymmetric box into two convex parts (part_a 0 and
    //    part_a 1) grazing part 0 of a compound floor+wall obstacle, then
    //    striking the vertical wall (part 1 at x = 1.5). The grazing floor
    //    recast must match (part_a = 0, part = 0) without exhausting the CCD
    //    impact budget, while the genuine hit against part 1 must still stop
    //    and reflect the body without tunneling.
    let compound_shard = Shape::Compound {
        parts: vec![
            convex_aabb([0.0, -0.25, -0.05], [0.5, 0.25, 0.05]),
            convex_aabb([-0.5, -0.25, -0.05], [0.0, 0.25, 0.05]),
        ],
    };
    let floor_and_wall = Shape::Compound {
        parts: vec![
            convex_aabb([-10.0, -1.0, -10.0], [10.0, 0.0, 10.0]),
            convex_aabb([1.5, 0.0, -10.0], [2.5, 4.0, 10.0]),
        ],
    };
    let mut w = Physics::new(PhysicsConfig {
        gravity: [0.0, 0.0, 0.0],
        ..Default::default()
    })
    .unwrap();
    put(
        &mut w,
        "arena",
        Body {
            restitution: 0.8,
            friction: 0.0,
            ..solid(floor_and_wall)
        },
        [0., 0., 0.],
    );
    let wb = dvec3(20.0, -50.0, 0.0);
    let w_world = q * wb;
    let v_corner_y = w_world.cross(r).y;
    let y0 = (-r.y + 5.0e-7) as f32;
    let shard = Body {
        ccd: true,
        restitution: 0.8,
        friction: 0.0,
        linear_damping: 0.0,
        angular_damping: 0.0,
        terrain: false,
        velocity: [20.0, (-v_corner_y - 0.002) as f32, 0.0],
        angular_velocity: w_world.to_array().map(|v| v as f32),
        ..body(compound_shard)
    };
    w.insert("shard", &shard, [0., y0, 0.], q_raw).unwrap();
    let mut rebounded = false;
    for tick in 1..=15u32 {
        w.step_at(&terrain, 0.0, tick)
            .unwrap_or_else(|e| panic!("compound-vs-compound tick {tick} failed: {e}"));
        let pose = w.pose("shard").unwrap();
        assert!(
            pose.translation[0] < 1.5 && pose.translation[1] > 0.0,
            "compound shard tunneled past wall or floor at tick {tick}: {pose:?}"
        );
        if pose.velocity[0] < 0.0 {
            rebounded = true;
        }
    }
    assert!(
        rebounded,
        "compound shard failed to resolve genuine non-grazing wall impact"
    );
}

#[test]
fn masks_disabled_and_sensor_contacts() {
    let mut w = free();
    put(
        &mut w,
        "walker",
        Body {
            layer: 2,
            mask: 4,
            ..body(capsule(0.3, 0.6))
        },
        [0.; 3],
    );
    put(
        &mut w,
        "goal",
        Body {
            layer: 4,
            mask: 2,
            sensor: true,
            ..solid(cube(0.2, 0.3, 0.4))
        },
        [0.; 3],
    );
    put(
        &mut w,
        "masked",
        Body {
            layer: 4,
            mask: 1,
            ..solid(sphere(1.))
        },
        [0.; 3],
    );
    run(&mut w, &void(), 1);
    assert_eq!(w.events().len(), 1);
    assert_eq!(w.events()[0].a, "goal");
    assert_eq!(w.pose("walker").unwrap().translation, [0.; 3]);
    w.apply("goal", BodyAction::Enabled(false)).unwrap();
    run(&mut w, &void(), 1);
    assert_eq!(w.events()[0].phase, ContactPhase::End);
    run(&mut w, &void(), 1);
    assert!(w.events().is_empty());
}

#[test]
fn spherical_bounce_apex_and_tangential_spin() {
    let mut w = Physics::default();
    let b = Body {
        restitution: 0.8,
        friction: 0.7,
        ccd: true,
        velocity: [2., 0., 0.],
        ..body(sphere(0.12))
    };
    put(&mut w, "ball", b, [0., 2.12, 0.]);
    let mut peak = 0f32;
    let mut bounced = false;
    for _ in 0..90 {
        run(&mut w, &Terrain::default(), 1);
        if !w.events().is_empty() {
            bounced = true;
        }
        if bounced {
            peak = peak.max(w.pose("ball").unwrap().translation[1]);
        }
    }
    near(peak, 0.12 + 2. * 0.8 * 0.8, 0.04);
    let p = w.pose("ball").unwrap();
    assert!(p.angular_velocity[2] < -1. && p.velocity[0] < 1.9);
}

#[test]
fn friction_on_kinematic_platform_and_stable_endpoint() {
    let mut w = Physics::default();
    put(
        &mut w,
        "lift",
        Body {
            kind: BodyKind::Kinematic,
            friction: 1.,
            ..body(cube(2., 0.1, 2.))
        },
        [0.; 3],
    );
    put(
        &mut w,
        "rider",
        Body {
            lock_rotation: true,
            friction: 1.,
            ..body(cube(0.2, 0.5, 0.2))
        },
        [0., 0.6, 0.],
    );
    run(&mut w, &void(), 60);
    for i in 1..=120 {
        let dest = [i as f32 / 120., i as f32 / 240., 0.];
        w.apply(
            "lift",
            BodyAction::KinematicTarget {
                translation: dest,
                rotation: IDENTITY,
            },
        )
        .unwrap();
        run(&mut w, &void(), 1);
    }
    let p = w.pose("rider").unwrap();
    assert_eq!(p.support.as_deref(), Some("lift"));
    near(p.translation[1], 1.1, 0.001);
    assert!(p.translation[0] > 0.9, "{p:?}");
    run(&mut w, &void(), 60);
    assert_eq!(w.pose("lift").unwrap().translation, [1., 0.5, 0.]);
    w.apply("lift", BodyAction::Enabled(false)).unwrap();
    run(&mut w, &void(), 30);
    assert!(w.pose("rider").unwrap().translation[1] < 0.);
}

#[test]
fn nearby_mesh_columns_match_single_lines_including_the_order_of_hits() {
    // Sloping floors, a wall, shared edges, and enough triangles to split
    // across leaves. A breakable mesh has a tree of separate sections.
    let mut vertices = vec![];
    let mut triangles = vec![];
    let mut sections = vec![];
    for i in 0..7u16 {
        let y = f32::from(i) * 0.25;
        let x = if i < 5 { 0. } else { 5. };
        let k = vertices.len() as u16;
        if i == 6 {
            vertices.extend([[x, 0., -2.], [x, 2., -2.], [x, 2., 2.], [x, 0., 2.]]);
        } else {
            vertices.extend([
                [x - 2., y, -2.], [x + 2., y, -2.],
                [x + 2., y + 0.5, 2.], [x - 2., y, 2.],
            ]);
        }
        triangles.extend([[k, k + 1, k + 2], [k + 2, k + 3, k]]);
        sections.extend([i, i]);
    }
    let mut floor = solid(Shape::Mesh { vertices, triangles });
    floor.triangle_sections = sections;
    let tilt = (Q::from_rotation_y(0.37) * Q::from_rotation_x(-0.34))
        .to_array().map(|v| v as f32);
    for split in [false, true] {
        floor.separate_sections = split;
        for rotation in [IDENTITY, tilt] {
            let mut w = Physics::default();
            w.insert("floor", &floor, [1., 0.5, -1.], rotation).unwrap();
            let near = w.nearby();
            let mut points = vec![[1., -1.], [-1., -3.], [3., 1.], [300., 500.]];
            points.extend((0..24 * 24).map(|i| {
                [(i % 24) as f32 * 0.25 - 2., (i / 24) as f32 * 0.25 - 4.]
            }));
            // Repeated and disjoint samples like the new edge of a moving patch.
            points.extend((0..39).map(|i| [if i % 2 == 0 { 1. } else { 6. }, -1.]));
            // More than a packet of hits on the shared diagonal forces
            // the scalar path for deep columns, without losing a layer.
            points.extend([[1., -1.]; 65]);
            let record = |k: usize, p: [f32; 3], n: [f32; 3]| (k, p.map(f32::to_bits), n.map(f32::to_bits));
            let mut singles = vec![];
            for (k, &point) in points.iter().enumerate() {
                near.faces_below("floor", std::iter::once(point), |_, p, n| singles.push(record(k, p, n)));
            }
            assert!(singles.len() > 100);
            let mut batch = vec![];
            near.faces_below("floor", points.into_iter(), |k, p, n| batch.push(record(k, p, n)));
            assert_eq!(batch, singles);
        }
    }
}

#[test]
fn triangle_floor_supports_three_shape_families() {
    let mut w = Physics::default();
    put(&mut w, "mesh", solid(mesh()), [0.; 3]);
    for (i, shape) in [sphere(0.2), cube(0.2, 0.2, 0.2), capsule(0.1, 0.1)]
        .into_iter()
        .enumerate()
    {
        put(
            &mut w,
            &format!("item{i}"),
            Body {
                ccd: true,
                ..body(shape)
            },
            [i as f32 - 1., 1., 0.],
        );
    }
    run(&mut w, &void(), 180);
    for i in 0..3 {
        let p = w.pose(&format!("item{i}")).unwrap();
        near(p.translation[1], 0.2, 0.002);
        assert_eq!(p.support.as_deref(), Some("mesh"));
    }
}

fn joint_world(kind: JointKind) -> Physics {
    let joint = Joint {
        id: None,
        a: "bob".into(),
        b: "pin".into(),
        anchor_a: [0.; 3],
        anchor_b: [0.; 3],
        kind,
        contacts: false,
        ..Joint::default()
    };
    let mut w = Physics::new(PhysicsConfig {
        joints: vec![joint],
        ..Default::default()
    })
    .unwrap();
    assert!(w.validate().is_err());
    put(&mut w, "bob", body(sphere(0.2)), [0., -1., 0.]);
    put(&mut w, "pin", solid(sphere(0.1)), [0.; 3]);
    w.validate().unwrap();
    w
}

#[test]
fn joint_rows_constrain_pendulum_rope_motor_and_fixed_pose() {
    for kind in [
        JointKind::Distance { distance: 1., spring: None },
        JointKind::Rope { length: 1. },
    ] {
        let mut w = joint_world(kind);
        w.apply("bob", BodyAction::Impulse([2., 0., 0.])).unwrap();
        for _ in 0..240 {
            run(&mut w, &void(), 1);
            let d = vec(w.pose("bob").unwrap().translation).length();
            assert!(d <= 1.001 && d > 0.99, "length {d}");
        }
    }
    let mut hinge = joint_world(JointKind::Hinge {
        axis_a: [0., 1., 0.],
        axis_b: [0., 1., 0.],
        motor_speed: 3.,
        max_torque: 1.,
        limits: None,
        spring: None,
    });
    run(&mut hinge, &void(), 60);
    let p = hinge.pose("bob").unwrap();
    near(p.angular_velocity[1], 3., 0.001);
    near(p.translation[1], 0., 0.001);
    let mut fixed = joint_world(JointKind::Fixed { rotation: q_y(1.) });
    run(&mut fixed, &void(), 30);
    let p = fixed.pose("bob").unwrap();
    near(p.rotation[1], -(0.5f32).sin(), 0.0001);
    assert_eq!(p.translation, [0.; 3]);
}

#[test]
fn failed_tick_is_transactional() {
    let mut w = free().limit_pairs(Some(1));
    for id in ["a", "b", "small"] {
        put(&mut w, id, body(sphere(0.1)), [1.; 3]);
    }
    w.apply("small", BodyAction::Force([10., 0., 0.])).unwrap();
    let before = w.clone();
    assert!(w.step(&void(), 0.).is_err());
    assert_eq!(before, w);
}

#[test]
fn ordered_snapshots_seek_and_continue_identically() {
    let mut w = Physics::default();
    let mut reversed = Physics::default();
    let ids = ["a", "b", "c", "d"];
    for (i, id) in ids.iter().enumerate() {
        let shape = if i % 2 == 0 {
            sphere(0.25)
        } else {
            cube(0.25, 0.25, 0.25)
        };
        let b = Body {
            ccd: true,
            restitution: 0.4,
            velocity: [0.01 * i as f32, 0., 0.],
            ..body(shape)
        };
        put(&mut w, id, b, [0., 1. + i as f32 * 0.8, 0.]);
    }
    for id in ids.iter().rev() {
        put(
            &mut reversed,
            id,
            w.body(id).unwrap().clone(),
            w.pose(id).unwrap().translation,
        );
    }
    let terrain = Terrain::default();
    for tick in 1..=10000 {
        if tick % 317 == 81 {
            let bits = crate::mix(0x12345678 ^ tick);
            let id = ids[(bits % 4) as usize];
            let impulse = [
                (bits >> 16) as f32 / 65536. - 0.5,
                1. + (bits % 8) as f32 * 0.25,
                (bits & 65535) as f32 / 65536. - 0.5,
            ];
            for world in [&mut w, &mut reversed] {
                world.apply(id, BodyAction::Impulse(impulse)).unwrap();
            }
        }
        run(&mut w, &terrain, 1);
        run(&mut reversed, &terrain, 1);
        if tick % 120 == 0 {
            let json = serde_json::to_vec(&reversed).unwrap();
            reversed = serde_json::from_slice(&json).unwrap();
            assert_eq!(
                serde_json::to_vec(&w).unwrap(),
                serde_json::to_vec(&reversed).unwrap()
            );
        }
        assert_eq!(w, reversed, "first disagreement at {tick}");
    }
}

fn walker() -> Body {
    Body {
        kind: BodyKind::Kinematic,
        ccd: true,
        ..body(capsule(0.3, 0.6))
    }
}
fn walk(w: &mut Physics, t: &Terrain, request: CharacterMove) -> Movement {
    let before = w.clone();
    let preview = w.move_and_slide(t, "walker", &request).unwrap();
    assert_eq!(before, *w);
    w.apply("walker", BodyAction::MoveAndSlide(request))
        .unwrap();
    let mut restored: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    run(w, t, 1);
    run(&mut restored, t, 1);
    assert_eq!(restored, *w);
    let m = w.pose("walker").unwrap().movement.clone().unwrap();
    assert_eq!(m, preview);
    m
}

#[test]
fn facing_and_controller_compose_in_either_order() {
    let mut w = Physics::default();
    put(
        &mut w,
        "walker",
        Body {
            shape: cube(0.1, 0.5, 0.6),
            ..walker()
        },
        [0., 0.5, 0.],
    );
    put(&mut w, "wall", solid(cube(0.1, 2., 1.)), [2., 0., 0.]);
    let t = Terrain::default();
    let req = CharacterMove {
        displacement: [3., 0., 0.],
        ..Default::default()
    };
    let orientation = q_y(std::f64::consts::FRAC_PI_2);
    let mut alternate = w.clone();
    w.apply(
        "walker",
        BodyAction::KinematicTarget {
            translation: [0., 0.5, 0.],
            rotation: orientation,
        },
    )
    .unwrap();
    let m = walk(&mut w, &t, req.clone());
    near(m.translation[0], 1.3, 0.001);
    alternate
        .apply("walker", BodyAction::MoveAndSlide(req))
        .unwrap();
    alternate
        .apply("walker", BodyAction::Rotation(orientation))
        .unwrap();
    run(&mut alternate, &t, 1);
    assert_eq!(w, alternate);
    near(
        w.pose("walker").unwrap().rotation[1],
        orientation[1],
        0.00001,
    );
}

#[test]
fn dense_static_scenery_only_generates_matching_mobile_pairs() {
    let mut w = Physics::default();
    for i in 0..2048 {
        let x = 8. * (i / 512) as f32;
        put(
            &mut w,
            &format!("tile{i}"),
            Body {
                layer: if i % 2 == 0 { 1 } else { 2 },
                ..solid(cube(1., 1., 1.))
            },
            [x, 0., 0.],
        );
    }
    for (name, x) in [("a", 0.), ("b", 0.), ("z", 24.)] {
        put(
            &mut w,
            name,
            Body {
                sensor: true,
                mask: 1,
                ..walker()
            },
            [x, 0., 0.],
        );
    }
    run(&mut w, &void(), 1);
    assert_eq!(w.events().len(), 3 * 256 + 1);
    assert_eq!(w.events()[0].a, "a");
    assert_eq!(w.events()[0].b, "b");
    assert!(
        w.events()
            .iter()
            .all(|e| e.sensor && e.phase == ContactPhase::Begin)
    );
    w.apply("z", BodyAction::Enabled(false)).unwrap();
    run(&mut w, &void(), 1);
    assert_eq!(
        w.events()
            .iter()
            .filter(|e| e.phase == ContactPhase::End)
            .count(),
        256
    );
}

#[test]
fn controller_slides_stops_and_replays() {
    let mut w = Physics::default();
    put(&mut w, "walker", walker(), [0., 0.9, 0.]);
    put(&mut w, "wall", solid(cube(0.1, 3., 3.)), [1., 0., 0.]);
    put(&mut w, "stop", solid(cube(3., 3., 0.1)), [0., 0., 2.]);
    let t = Terrain::default();
    let m = walk(
        &mut w,
        &t,
        CharacterMove {
            displacement: [2., 0., 1.],
            ..Default::default()
        },
    );
    near(m.translation[0], 0.6, 0.001);
    near(m.translation[2], 1., 0.001);
    assert!(m.grounded && m.blocked && !m.stepped);
    assert_eq!(m.support.as_deref(), Some(GROUND_ID));
    let m = walk(
        &mut w,
        &t,
        CharacterMove {
            displacement: [2., 0., 2.],
            ..Default::default()
        },
    );
    near(m.translation[0], 0.6, 0.001);
    near(m.translation[2], 1.6, 0.001);
}

// A rounded foot can touch an unwalkable edge just above a walkable floor.
// The mesh is tilted by less than half a degree. Its slight fall separates
// the contacts and exposes a missed support that a flat floor masks.
fn riser_world(at: [f32; 3], with_floor: bool) -> Physics {
    let mut w = Physics::default();
    put(
        &mut w,
        "walker",
        Body {
            shape: capsule(0.235, 0.605),
            ..walker()
        },
        at,
    );
    put(
        &mut w,
        "riser",
        solid(cube(1., 0.1275, 0.19166667)),
        [0., 16.0075, 3.3083334],
    );
    if with_floor {
        let height = |x: f64, z: f64| {
            (16.000328
                - ((x + 1.2136874) * 0.0054728976 + (z - 3.3738503) * 0.0041214703) / 0.9999765)
                as f32
        };
        let vertices = [[-6., 0.], [-6., 9.], [3., 9.], [3., 0.]]
            .map(|[x, z]| [x as f32, height(x, z), z as f32]);
        put(
            &mut w,
            "bed",
            solid(Shape::Mesh {
                vertices: vertices.to_vec(),
                triangles: vec![[0, 1, 2], [0, 2, 3]],
            }),
            [0.; 3],
        );
    }
    w
}

fn riser_motion(dx: f32, dy: f32, dz: f32) -> CharacterMove {
    CharacterMove {
        displacement: [dx / 60., dy / 60., dz / 60.],
        step_height: 0.204,
        snap_distance: 0.14,
        ..Default::default()
    }
}

#[test]
fn controller_recovers_beside_a_riser_on_a_slanted_floor() {
    let mut w = riser_world([-1.22603, 16.84125, 3.22578], true);
    let mut vy = 0_f32;
    let mut longest_fall = 0;
    let mut fall = 0;
    for tick in 1..=85 {
        vy = if w.pose("walker").unwrap().grounded {
            0.
        } else {
            (vy - 19. / 60.).max(-16.)
        };
        let request = if tick <= 55 {
            riser_motion(0.18, vy, 1.79)
        } else {
            riser_motion(-5.45018, vy, 0.73863)
        };
        let result = walk(&mut w, &void(), request);
        fall = if result.grounded { 0 } else { fall + 1 };
        longest_fall = longest_fall.max(fall);
    }
    let p = w.pose("walker").unwrap();
    assert!(p.translation[0] < -3.6 && p.grounded, "{p:?}");
    assert!(longest_fall < 4, "ungrounded for {longest_fall} ticks");
}

#[test]
fn controller_can_leave_a_lip_at_terminal_fall_speed() {
    for with_floor in [true, false] {
        let mut w = riser_world([-1.2124, 16.84057, 3.37482], with_floor);
        let m = walk(&mut w, &void(), riser_motion(-5.45, -16., 0.74));
        assert!(m.displacement[0] < -0.08, "{m:?}");
        assert!(m.displacement[2] > 0.009, "{m:?}");
        if with_floor {
            assert_eq!(m.support.as_deref(), Some("bed"), "{m:?}");
        } else {
            assert!(!m.grounded && m.displacement[1] < -0.1, "{m:?}");
        }
    }
}

/// A 1.68 m capsule walks at a tread under a ceiling, stepping by at most
/// 0.204 m. Every tick is checked for overlap and for a jump.
fn low_step(riser: f32, step: Body, more: &[(&str, Body, [f32; 3])]) -> (bool, [f32; 3]) {
    let mut w = Physics::default();
    let body = Body {
        shape: capsule(0.235, 0.605),
        ..walker()
    };
    put(&mut w, "walker", body, [0., 0.84, 0.]);
    put(&mut w, "floor", solid(cube(4., 0.1, 1.)), [0., -0.1, 0.]);
    put(&mut w, "step", step, [2., riser * 0.5, 0.]);
    for (id, body, at) in more {
        put(&mut w, id, body.clone(), *at);
    }
    let (mut stepped, mut last) = (false, 0.84);
    for tick in 0..60 {
        let m = walk(&mut w, &void(), riser_motion(1.8, 0., 0.));
        stepped |= m.stepped;
        let p = w.pose("walker").unwrap();
        assert!(p.grounded && p.translation[1] - last <= riser + 0.0005, "{tick} {m:?}");
        last = p.translation[1];
        let query = PhysicsQuery::Overlap {
            shape: capsule(0.235, 0.605),
            translation: p.translation,
            rotation: [0., 0., 0., 1.],
            filter: QueryFilter {
                ignore: Some("walker".into()),
                limit: 8,
                ..Default::default()
            },
        };
        let hits = w.query(&void(), &query).unwrap();
        assert!(hits.iter().all(|h| h.penetration < 0.00001), "{tick} {hits:?}");
    }
    (stepped, w.pose("walker").unwrap().translation)
}

#[test]
fn a_low_ceiling_stops_only_a_step_whose_final_pose_does_not_fit() {
    let tread = |h: f32| solid(cube(1., h * 0.5, 1.));
    let roof = |x: f32, y: f32| ("roof", solid(cube(2., 0.1, 1.)), [x, y + 0.1, 0.]);
    let over = 2. + 1.; // a lintel that starts above the edge of the tread
    for (riser, x, y, fits) in [
        (0.108, 1., 2.05, true),
        (0.108, 1., 1.85, true),
        (0.108, over, 1.85, true),
        (0.108, 1., 1.79, true),
        (0.108, over, 1.79, true),
        (0.108, 1., 1.787, false),
        (0.108, over, 1.787, false),
        (0.203, 1., 1.885, true),
        (0.210, 1., 1.95, false),
        (0.210, over, 1.95, false),
        (0.210, 1., 2.5, false),
    ] {
        let (stepped, at) = low_step(riser, tread(riser), &[roof(x, y)]);
        assert_eq!(stepped, fits, "{riser} {x} {y} {at:?}");
        if fits {
            assert!(at[0] > 1.7, "{riser} {x} {y} {at:?}");
            near(at[1], 0.84 + riser, 0.001);
        } else {
            assert!(at[0] < 0.9 && at[1] < 0.9, "{riser} {x} {y} {at:?}");
        }
    }
    // The tread and the ceiling can be one body.
    let slab = |y: f32| Shape::Convex {
        vertices: [-1., 1.].iter().flat_map(|&x| [-0.054, 0.054].map(|v| (x, v)))
            .flat_map(|(x, v)| [-1., 1.].map(|z| [x, y + v, z])).collect(),
        triangles: vec![[0, 1, 3], [0, 3, 2], [4, 6, 7], [4, 7, 5], [0, 4, 5], [0, 5, 1],
            [2, 3, 7], [2, 7, 6], [0, 2, 6], [0, 6, 4], [1, 5, 7], [1, 7, 3]],
    };
    let hall = solid(Shape::Compound { parts: vec![slab(0.), slab(1.85)] });
    let (stepped, at) = low_step(0.108, hall, &[]);
    assert!(stepped && at[0] > 1.7, "{at:?}");
    // No room is no reason to climb a wall, a post on the tread or a slope
    // that is too steep.
    let ramp = Shape::Convex {
        vertices: vec![[-1., -0.054, -1.], [-1., -0.054, 1.], [1., -0.054, -1.], [1., -0.054, 1.], [1., 3., -1.], [1., 3., 1.]],
        triangles: vec![[0, 2, 3], [0, 3, 1], [2, 4, 5], [2, 5, 3], [0, 1, 5], [0, 5, 4], [0, 4, 2], [1, 3, 5]],
    };
    let post = ("post", solid(cube(0.05, 1., 1.)), [1.1, 1., 0.]);
    for (step, more) in [
        (solid(cube(1., 3., 1.)), vec![roof(1., 1.85)]),
        (tread(0.108), vec![roof(1., 1.85), post]),
        (solid(ramp), vec![roof(1., 1.85)]),
    ] {
        let (stepped, at) = low_step(0.108, step, &more);
        assert!(!stepped && at[0] < 0.9 && at[1] < 0.9, "{at:?}");
    }
    // Nor does an airborne character step up under one.
    let mut w = Physics::default();
    let body = Body { shape: capsule(0.235, 0.605), ..walker() };
    put(&mut w, "walker", body, [0.72, 0.86, 0.]);
    put(&mut w, "step", tread(0.108), [2., 0.054, 0.]);
    let (id, body, at) = roof(1., 1.85);
    put(&mut w, id, body, at);
    for _ in 0..12 {
        let m = walk(&mut w, &void(), riser_motion(1.8, -1., 0.));
        assert!(!m.grounded && !m.stepped && m.displacement[1] <= 0., "{m:?}");
    }
}

#[test]
fn capsule_steps_up_only_with_headroom_and_walkable_tread() {
    for (riser, roof, success) in [(0.2, false, true), (0.5, false, false), (0.2, true, false)] {
        let mut w = Physics::default();
        put(&mut w, "walker", walker(), [0., 0.9, 0.]);
        put(
            &mut w,
            "step",
            solid(cube(1., riser * 0.5, 1.)),
            [2., riser * 0.5, 0.],
        );
        if roof {
            put(&mut w, "ceiling", solid(cube(2., 0.1, 1.)), [1., 2., 0.]);
        }
        let mut stepped = false;
        for _ in 0..40 {
            let m = walk(
                &mut w,
                &Terrain::default(),
                CharacterMove {
                    displacement: [0.05, 0., 0.],
                    ..Default::default()
                },
            );
            stepped |= m.stepped;
        }
        let p = w.pose("walker").unwrap();
        if success {
            assert!(stepped && p.grounded, "{p:?}");
            assert!(p.translation[0] > 1.8, "{p:?}");
            near(p.translation[1], 0.9 + riser, 0.001);
            assert_eq!(p.support.as_deref(), Some("step"));
        } else {
            assert!(!stepped && p.translation[0] < 0.8, "{p:?}");
        }
    }
}

#[test]
fn controller_falls_past_an_unsupported_edge_without_climbing() {
    // Holding into the lip must not turn the downward slide into an uphill
    // boost. There is no landing in snap range below or in front.
    let mut w = riser_world([-1.2124, 16.84057, 3.37482], false);
    for _ in 0..12 {
        let m = walk(&mut w, &void(), riser_motion(4., -3., 0.));
        assert!(!m.grounded && !m.stepped, "{m:?}");
        assert!(m.displacement[1] <= 0., "{m:?}");
    }
    assert!(w.pose("walker").unwrap().translation[1] < 16.4);
}

#[test]
fn controller_inherits_translation_and_rotation_of_the_support() {
    let mut w = Physics::default();
    put(&mut w, "walker", walker(), [1., 1., 0.]);
    put(
        &mut w,
        "platform",
        Body {
            kind: BodyKind::Kinematic,
            ..body(cube(3., 0.1, 3.))
        },
        [0.; 3],
    );
    w.apply(
        "platform",
        BodyAction::KinematicTarget {
            translation: [1., 0.4, 0.],
            rotation: q_y(std::f64::consts::FRAC_PI_2),
        },
    )
    .unwrap();
    let m = walk(&mut w, &void(), CharacterMove::default());
    assert_eq!(m.support.as_deref(), Some("platform"));
    near(m.translation[0], 1., 0.001);
    near(m.translation[1], 1.4, 0.001);
    near(m.translation[2], -1., 0.001);
}

fn gentle_rise() -> Terrain {
    Terrain {
        brushes: vec![crate::terrain::Brush {
            center: [-10., -6.],
            radius: 8.4,
            core: 0.,
            add: 0.23,
            level: None,
        }],
        ..Default::default()
    }
}

#[test]
fn controller_follows_a_curved_tangent_from_rest() {
    // Foot pose reached after stepping off a paved path onto a 1° rise.
    let t = gentle_rise();
    let mut w = Physics::default();
    let start = [-16.150019, 0.9111853, -2.100007];
    put(&mut w, "walker", walker(), start);
    for i in 1..=36 {
        let m = walk(
            &mut w,
            &t,
            CharacterMove {
                displacement: [0.025018692, 0., -0.024992943],
                ..Default::default()
            },
        );
        assert!(m.grounded && !m.blocked && !m.stepped, "{i}: {m:?}");
        assert_eq!(m.support.as_deref(), Some(GROUND_ID));
        assert!(m.displacement[0] > 0.024 && m.displacement[2] < -0.024);
        let [x, y, z] = m.translation;
        near(y, t.height(x, z) + 0.9, 0.001);
    }
}

#[test]
fn controller_cannot_use_tangent_clearance_to_clip_a_ceiling() {
    let t = gentle_rise();
    let mut w = Physics::default();
    let start = [-16.150019, 0.9111853, -2.100007];
    let bottom = start[1] + 0.90005;
    put(&mut w, "walker", walker(), start);
    put(
        &mut w,
        "ceiling",
        solid(cube(2., 0.2, 2.)),
        [start[0], bottom + 0.2, start[2]],
    );
    for _ in 0..5 {
        let m = walk(
            &mut w,
            &t,
            CharacterMove {
                displacement: [0.025018692, 0., -0.024992943],
                ..Default::default()
            },
        );
        assert!(m.translation[1] + 0.9 <= bottom + 1e-6, "{m:?}");
        assert!(m.translation[0] < start[0] + 0.005);
    }
}

#[test]
fn controller_classifies_an_authored_height_field() {
    let mut t = Terrain::default();
    t.field = Some(crate::terrain::HeightField {
        origin: [-2., -2.],
        spacing: 4.,
        columns: 2,
        rows: 2,
        cm: vec![-100, 100, -100, 100],
    });
    for (slope, walkable) in [(12., false), (40., true)] {
        let mut w = Physics::default();
        put(
            &mut w,
            "walker",
            walker(),
            [0., 0.6 + 0.3 * 1.25f32.sqrt(), 0.],
        );
        for _ in 0..10 {
            let m = walk(
                &mut w,
                &t,
                CharacterMove {
                    displacement: [0.05, 0., 0.],
                    max_slope_degrees: slope,
                    ..Default::default()
                },
            );
            assert_eq!(m.grounded, walkable, "{m:?}");
        }
        let p = w.pose("walker").unwrap();
        if walkable {
            assert!(p.translation[0] > 0.35, "{p:?}");
            near(
                p.translation[1],
                0.6 + 0.3 * 1.25f32.sqrt() + p.translation[0] * 0.5,
                0.001,
            );
        } else {
            assert!(p.translation[0] < 0.02, "{p:?}");
        }
    }
}

#[test]
fn wheel_suspension_supports_drives_and_brakes_a_chassis() {
    let mut w = Physics::default();
    put(
        &mut w,
        "car",
        Body {
            mass: 1200.,
            ..body(cube(0.8, 0.18, 1.7))
        },
        [0., 0.66, 0.],
    );
    let wheels = [
        [-0.7, 0., 1.3],
        [0.7, 0., 1.3],
        [-0.7, 0., -1.3],
        [0.7, 0., -1.3],
    ]
    .map(|mount| Wheel {
        mount,
        ..Default::default()
    });
    let t = Terrain::default();
    let drive = |w: &mut Physics, force: f32, brake: f32| {
        for wheel in wheels {
            w.apply(
                "car",
                BodyAction::Wheel(Wheel {
                    drive: force,
                    brake,
                    ..wheel
                }),
            )
            .unwrap();
        }
        run(w, &t, 1);
    };
    for _ in 0..180 {
        drive(&mut w, 0., 0.);
    }
    let p = w.pose("car").unwrap();
    near(p.translation[1], 0.65 - 9.81 * 1200. / (4. * 30000.), 0.001);
    assert!(p.grounded && p.wheels.len() == 4 && p.wheels.iter().all(|w| w.hit.is_some()));
    for _ in 0..60 {
        drive(&mut w, 1000., 0.)
    }
    near(w.pose("car").unwrap().velocity[2], -4000. / 1200., 0.02);
    for _ in 0..120 {
        drive(&mut w, 0., 2000.)
    }
    near(w.pose("car").unwrap().velocity[2], 0., 0.02);
}

#[test]
fn water_lifts_only_in_submerged_regions() {
    let mut sea = Terrain {
        water: crate::Water::Sea,
        elevation: -5.,
        ..Default::default()
    };
    let mut w = Physics::default();
    put(
        &mut w,
        "float",
        Body {
            buoyancy: 2.,
            ..body(sphere(0.5))
        },
        [0., -2., 0.],
    );
    run(&mut w, &sea, 30);
    assert!(w.pose("float").unwrap().velocity[1] > 0.);
    run(&mut w, &sea, 600);
    near(w.pose("float").unwrap().translation[1], 0., 0.015);
    sea.water = crate::Water::Dry;
    run(&mut w, &sea, 60);
    assert!(w.pose("float").unwrap().translation[1] < -4.);
}

#[test]
fn bodies_float_in_a_pool_below_a_deck_opening() {
    let sea = Terrain {
        form: Landform::Void,
        water: crate::Water::Sea,
        ..Default::default()
    };
    let field = crate::plugin::services::TerrainWaterFallback { terrain: sea.clone(), water_y: 0. };
    // The level's own water, then the same water as a plugin offers it.
    for native in [None, Some(&field as &dyn crate::plugin::services::WaterField)] {
        let mut w = Physics::default();
        put(&mut w, "deck", solid(cube(5., 0.25, 5.)), [9., 3., 0.]);
        put(&mut w, "float", Body { buoyancy: 2., ..body(sphere(0.5)) }, [0., -2., 0.]);
        for tick in 1..=600 {
            w.step_at_with_water(&sea, 0., tick, native).unwrap();
        }
        let y = w.pose("float").unwrap().translation[1];
        assert!(y.abs() < 0.02, "native {}: {y}", native.is_some());
    }
    // The room below extends under the static deck. The deck above it is no bank.
    for native in [None, Some(&field as &dyn crate::plugin::services::WaterField)] {
        let mut w = Physics::default();
        put(&mut w, "deck", solid(cube(5., 0.25, 5.)), [9., 3., 0.]);
        put(&mut w, "float", Body { buoyancy: 2., ..body(cube(0.5, 0.25, 0.5)) }, [9., -2., 0.]);
        put(&mut w, "top", body(cube(0.5, 0.5, 0.5)), [9., 4., 0.]);
        for tick in 1..=600 {
            w.step_at_with_water(&sea, 0., tick, native).unwrap();
        }
        let y = w.pose("float").unwrap().translation[1];
        assert!(y.abs() < 0.02, "under the deck, native {}: {y}", native.is_some());
        near(w.pose("top").unwrap().translation[1], 3.75, 0.02);
    }
}

#[test]
fn torque_free_asymmetric_body_preserves_angular_momentum() {
    let mut w = free();
    put(
        &mut w,
        "rotor",
        Body {
            angular_velocity: [2., 3., 1.2],
            ..body(cube(0.5, 0.3, 0.8))
        },
        [0.; 3],
    );
    let momentum = |w: &Physics| {
        let p = w.pose("rotor").unwrap();
        let spin = vec(p.angular_velocity);
        let l = motion::transform_tensor(
            quat(p.rotation),
            motion::inertia(w.body("rotor").unwrap()),
            spin,
        );
        (l, l.dot(spin) * 0.5)
    };
    let (start, energy) = momentum(&w);
    run(&mut w, &void(), 1200);
    let (end, final_energy) = momentum(&w);
    assert!(start.distance(end) < 0.001, "{start:?} -> {end:?}");
    assert!(
        (energy - final_energy).abs() / energy < 0.005,
        "{energy} -> {final_energy}"
    );
    w.apply("rotor", BodyAction::Torque([1., 0., 0.])).unwrap();
    run(&mut w, &void(), 1);
    let delta = momentum(&w).0 - end;
    assert!(delta.distance(V::X / 60.) < 0.00001, "{delta:?}");
}

#[test]
fn dynamic_stack_remains_stable() {
    let mut w = Physics::default();
    for i in 0..4 {
        let y = 0.5 + i as f32 * 1.02;
        put(
            &mut w,
            &format!("crate{i}"),
            body(cube(0.5, 0.5, 0.5)),
            [0., y, 0.],
        );
    }
    run(&mut w, &Terrain::default(), 600);
    for (i, (id, p)) in w.poses().enumerate() {
        assert!(p.grounded, "{id} {p:?}");
        near(p.translation[1], 0.5 + i as f32, 0.02);
        assert!(
            p.translation[0].abs() < 0.05 && p.translation[2].abs() < 0.05,
            "{id} {p:?}"
        );
        assert!(p.sleeping, "{id} {p:?}");
    }
    // On steep hills too, where the ground rises 4 to 5 mm into the middle of
    // the lowest crate and it could stand on that and a few corners in turn.
    use glam::{Quat, Vec3, vec3};
    let hills = Terrain { form: Landform::Hills, seed: 7, relief: 3., wavelength: 19., ..Default::default() };
    for (x, z) in [(33.7f32, -40f32), (-3.5, -13.9), (5.8, -13.9)] {
        let corner = |i: u32| hills.height(x + (i & 1) as f32 - 0.5, z + (i >> 1) as f32 - 0.5);
        let (a, b, c, d) = (corner(0), corner(1), corner(2), corner(3));
        let up = vec3((a + c - b - d) / 2., 1., (a + b - c - d) / 2.).normalize();
        let turn = Quat::from_rotation_arc(Vec3::Y, up).to_array();
        for high in 1..=2 {
            let mut w = Physics::default();
            for i in 0..high {
                let p = vec3(x, hills.height(x, z) + 0.01, z) + up * (0.5 + i as f32 * 1.002);
                w.insert(&format!("crate{i}"), &body(cube(0.5, 0.5, 0.5)), p.to_array(), turn).unwrap();
            }
            run(&mut w, &hills, 180);
            assert!(w.poses().all(|(_, p)| p.sleeping), "{high} at {x}, {z}: {:?}", w.poses().collect::<Vec<_>>());
        }
    }
    // Set down upright against uneven or sloping ground, stacks come to rest and keep standing.
    let hills = Terrain { form: crate::Landform::Hills, relief: 0.1, wavelength: 10., elevation: 0., ..Default::default() };
    let slope = 3f32.to_radians();
    for tilted in [false, true] {
        let ground = if tilted { void() } else { hills.clone() };
        let height = |x: f32, z: f32| if tilted { 0.5 / slope.cos() + x * slope.tan() } else { ground.height(x, z) };
        let mut w = Physics::default();
        if tilted {
            let turned = glam::Quat::from_rotation_z(slope).to_array();
            w.insert("ground", &Body { kind: BodyKind::Static, friction: 0.7, ..body(cube(20., 0.5, 20.)) }, [0.; 3], turned).unwrap();
        }
        let mut rest = std::collections::BTreeMap::new();
        for (k, high) in [3, 5, 8, 3, 5, 8].into_iter().enumerate() {
            let (x, z) = ((k % 3) as f32 * 5.3 - 5., (k / 3) as f32 * 5.7 - 3.);
            let e = 0.25;
            let up = glam::Vec3::new(height(x - e, z) - height(x + e, z), 2. * e, height(x, z - e) - height(x, z + e)).normalize();
            let turn = glam::Quat::from_rotation_arc(glam::Vec3::Y, up);
            let low = [[-e, -e], [e, -e], [-e, e], [e, e], [0., 0.]].map(|[a, c]| {
                let v = glam::Vec3::new(x, 0., z) + turn * glam::Vec3::new(a, 0., c);
                (height(v.x, v.z) - v.y) * up.y
            });
            let low = low.into_iter().fold(f32::MIN, f32::max);
            for i in 0..high {
                let at = glam::Vec3::new(x, 0., z) + up * (low + 0.2502 + i as f32 * 0.5002);
                let id = format!("stack{k}.{i}");
                w.insert(&id, &body(cube(e, e, e)), at.to_array(), turn.to_array()).unwrap();
                rest.insert(id, at);
            }
        }
        run(&mut w, &ground, 600);
        for (id, p) in w.poses().filter(|(id, _)| id.starts_with("stack")) {
            let moved = glam::Vec3::from_array(p.translation).distance(rest[id]);
            assert!(p.sleeping && moved < 0.03, "{id} moved {moved} m, tilted {tilted}: {p:?}");
        }
    }
}

#[test]
fn angular_ccd_senses_a_thin_rotating_bar() {
    let mut w = Physics::new(PhysicsConfig {
        substeps: 1,
        ..Default::default()
    })
    .unwrap();
    put(
        &mut w,
        "bar",
        Body {
            kind: BodyKind::Kinematic,
            ccd: true,
            ..body(cube(1.6, 0.02, 0.02))
        },
        [0.; 3],
    );
    put(
        &mut w,
        "sensor",
        Body {
            sensor: true,
            ..solid(sphere(0.04))
        },
        [1., 0., -1.],
    );
    w.apply(
        "bar",
        BodyAction::KinematicTarget {
            translation: [0.; 3],
            rotation: q_y(std::f64::consts::FRAC_PI_2),
        },
    )
    .unwrap();
    run(&mut w, &void(), 1);
    assert_eq!(w.events().len(), 1);
    assert!(w.events()[0].sensor);
    run(&mut w, &void(), 1);
    assert_eq!(w.events()[0].phase, ContactPhase::End);
}

#[test]
fn long_rotor_casts_cover_near_hub_contacts() {
    let mut w = Physics::new(PhysicsConfig {
        substeps: 1,
        ..Default::default()
    })
    .unwrap();
    put(
        &mut w,
        "rotor",
        Body {
            kind: BodyKind::Kinematic,
            ccd: true,
            ..body(cube(10., 0.02, 0.02))
        },
        [0.; 3],
    );
    for (id, shape) in [
        ("ball", sphere(0.02)),
        ("block", cube(0.012, 0.1, 0.012)),
        (
            "sheet",
            Shape::Mesh {
                vertices: vec![[-0.01, -0.1, 0.], [-0.01, 0.1, 0.], [0.01, 0., 0.]],
                triangles: vec![[0, 1, 2]],
            },
        ),
    ] {
        put(
            &mut w,
            id,
            Body {
                sensor: true,
                ..solid(shape)
            },
            [0.14, 0., -0.14],
        );
    }
    w.apply(
        "rotor",
        BodyAction::KinematicTarget {
            translation: [0.; 3],
            rotation: q_y(std::f64::consts::FRAC_PI_2),
        },
    )
    .unwrap();
    run(&mut w, &void(), 1);
    assert_eq!(w.events().len(), 3, "{:?}", w.events());
    assert!(
        w.events()
            .iter()
            .all(|e| e.sensor && e.phase == ContactPhase::Begin)
    );
}

#[test]
fn rotating_capsule_is_invariant_to_axial_spin() {
    let mut w = free();
    put(
        &mut w,
        "tall",
        Body {
            velocity: [30., 0., 0.],
            angular_velocity: [0., 750., 0.],
            ccd: true,
            ..body(capsule(0.02, 2.))
        },
        [-0.18, 0., 0.],
    );
    put(&mut w, "panel", solid(cube(0.005, 3., 1.)), [0.; 3]);
    run(&mut w, &void(), 1);
    let p = w.pose("tall").unwrap();
    assert!(p.translation[0] < 0., "{p:?}");
}

#[test]
fn contact_and_snapshot_limits_are_enforced_atomically() {
    let mut w = free();
    // 182 coincident sensors touch in 16,471 pairs, beyond the legacy 16,384 cap.
    for i in 0..182 {
        put(
            &mut w,
            &format!("s{i}"),
            Body {
                sensor: true,
                ..body(sphere(1.))
            },
            [0.; 3],
        );
    }
    w.step(&void(), 0.).unwrap();
    assert_eq!(w.events().len(), 182 * 181 / 2);
    let data = serde_json::to_value(&w).unwrap();
    let restored: Physics = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(restored, w);

    // Invalid snapshots are still rejected.
    let mut bad = data;
    bad["bodies"]["s0"]["pose"]["rotation"] = serde_json::json!([0., 0., 0., 0.]);
    assert!(serde_json::from_value::<Physics>(bad).is_err());

    // Step failures remain atomic and leave committed state untouched.
    let mut atomic = free().limit_pairs(Some(1));
    for id in ["a", "b", "c"] {
        let velocity = [100., 0., 0.];
        put(&mut atomic, id, Body { velocity, ..body(sphere(0.5)) }, [0.; 3]);
    }
    let before = atomic.clone();
    assert!(atomic.step(&void(), 0.).is_err());
    assert_eq!(atomic, before);
}

#[test]
fn large_broadphase_candidates_and_ccd_impacts_succeed() {
    // 364 coincident sensors generate 66,066 pairs (> legacy 65,536 MAX_CANDIDATES and 16,384 MAX_CONTACTS).
    let mut w = Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        substeps: 1,
        iterations: 1,
        ..Default::default()
    })
    .unwrap();
    for i in 0..364 {
        put(
            &mut w,
            &format!("s{i}"),
            Body {
                sensor: true,
                ..body(sphere(1.))
            },
            [0.; 3],
        );
    }
    w.step(&void(), 0.).unwrap();
    assert_eq!(w.events().len(), 364 * 363 / 2);

    // A project's own limit ends the tick with an error that names a body in the
    // crowd, leaves the world as it was and is kept by a save.
    let mut tight = w.clone().limit_pairs(Some(66_065));
    put(&mut tight, "a0", body(sphere(1.)), [9., 0., 0.]);
    let before = tight.clone();
    let error = tight.step(&void(), 0.).unwrap_err();
    assert!(error.contains("More than 66065 pairs") && error.contains("363 others overlap \"s1\""), "{error}");
    assert_eq!(tight, before);
    let saved: Physics = serde_json::from_str(&serde_json::to_string(&tight).unwrap()).unwrap();
    assert_eq!(saved.most_pairs(), 66_065);
    tight.limit_pairs(Some(66_066)).step(&void(), 0.).unwrap();
    assert_eq!(w.most_pairs(), crate::budgets::DEFAULT_WORLD_PAIRS);

    // 40 staggered CCD projectiles hit 40 walls at 40 distinct fractions within one substep (> legacy 32 MAX_IMPACTS).
    let mut ccd = Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        substeps: 1,
        iterations: 4,
        ..Default::default()
    })
    .unwrap();
    for i in 0..40 {
        let z = i as f32 * 2.;
        put(
            &mut ccd,
            &format!("w{i}"),
            Body {
                friction: 0.,
                restitution: 0.,
                ..solid(cube(0.05, 0.5, 0.5))
            },
            [0.05, 0., z],
        );
        put(
            &mut ccd,
            &format!("p{i}"),
            Body {
                velocity: [20., 0., 0.],
                friction: 0.,
                restitution: 0.,
                ccd: true,
                ..body(sphere(0.01))
            },
            [-(0.02 + 0.005 * i as f32), 0., z],
        );
    }
    ccd.step(&void(), 0.).unwrap();
    for i in 0..40 {
        let pos = ccd.pose(&format!("p{i}")).unwrap().translation;
        assert!(pos[0] < 0., "p{i} tunneled past wall: {pos:?}");
    }
}

#[test]
fn refreshed_mesh_index_finds_transformed_geometry_after_restore() {
    let mut vertices = vec![];
    let mut triangles = vec![];
    let side = 32u16;
    for x in 0..=side {
        for z in 0..=side {
            vertices.push([x as f32, 0., z as f32]);
        }
    }
    for x in 0..side {
        for z in 0..side {
            let a = x * (side + 1) + z;
            let b = a + side + 1;
            triangles.extend([[a, a + 1, b], [b, b + 1, a + 1]]);
        }
    }
    let mut w = free();
    let floor = solid(Shape::Mesh {
        vertices,
        triangles,
    });
    w.insert("floor", &floor, [7., 2., 7.], q_y(0.72)).unwrap();
    let bytes = serde_json::to_vec(&w).unwrap();
    let restored: Physics = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(w, restored);
    let q = quat(w.pose("floor").unwrap().rotation);
    for i in 0..32 {
        let p = q * dvec3(i as f64 + 0.25, 3., 31.75 - i as f64) + dvec3(7., 2., 7.);
        let query = ray(arr(p), [0., -1., 0.]);
        let hit = restored.query(&void(), &query).unwrap();
        assert_eq!(hit.len(), 1);
        near(hit[0].distance, 3., 0.0001);
    }
}

#[test]
fn movement_does_not_ignore_a_wall_connected_to_the_floor_mesh() {
    let mut w = Physics::default();
    let wall = Shape::Mesh {
        vertices: vec![
            [-2., 0., -2.],
            [2., 0., -2.],
            [2., 0., 2.],
            [-2., 0., 2.],
            [1., 0., -2.],
            [1., 0., 2.],
            [1., 3., 2.],
            [1., 3., -2.],
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]],
    };
    put(&mut w, "room", solid(wall), [0.; 3]);
    put(&mut w, "walker", walker(), [0., 0.9, 0.]);
    let m = walk(
        &mut w,
        &void(),
        CharacterMove {
            displacement: [2., 0., 0.],
            ..Default::default()
        },
    );
    assert!(m.blocked, "{m:?}");
    near(m.translation[0], 0.7, 0.001);
}

#[test]
fn command_batch_distinguishes_motion_and_input_failures() {
    let values = serde_json::json!([
        {"type":"moveAndSlide","value":{"displacement":[0.03,0,0],"stepHeight":0.24}},
        {"type":"wheel","value":{"mount":[0.7,0,1.3],"drive":1000}},
        {"type":"rotation","value":[0,0,0,1]},
        {"type":"wake"}
    ]);
    let actions: Vec<BodyAction> = serde_json::from_value(values).unwrap();
    let mut w = Physics::default();
    put(&mut w, "walker", walker(), [0., 0.9, 0.]);
    for index in [2, 3, 0] {
        w.apply("walker", actions[index].clone()).unwrap();
    }
    let before = w.clone();
    assert!(w.apply("walker", actions[1].clone()).is_err());
    assert_eq!(before, w);
    run(&mut w, &Terrain::default(), 1);
    near(w.pose("walker").unwrap().translation[0], 0.03, 0.0001);
}

#[test]
fn signed_zero_has_one_checkpoint_encoding() {
    let make = |z: f32| {
        let mut w = Physics::new(PhysicsConfig {
            gravity: [z, -9.81, z],
            ..Default::default()
        })
        .unwrap();
        w.insert(
            "b",
            &Body {
                gravity_scale: z,
                velocity: [z; 3],
                angular_velocity: [z; 3],
                friction: z,
                shape: capsule(0.25, z),
                ..Default::default()
            },
            [z; 3],
            [z, z, z, 1.],
        )
        .unwrap();
        w.apply("b", BodyAction::Velocity([1., z, z])).unwrap();
        w
    };
    let a = make(-0.);
    let b = make(0.);
    assert_eq!(crate::fingerprint(&a), crate::fingerprint(&b));
    let mut changed = serde_json::to_value(&a).unwrap();
    changed["bodies"]["b"]["pose"]["sleeping"] = true.into();
    assert!(serde_json::from_value::<Physics>(changed).is_err());
}

const GUIDE: &str = include_str!("../../../../docs/physics.md");

fn guide_json(index: usize) -> serde_json::Value {
    let block = GUIDE
        .split("```json\n")
        .nth(index + 1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    serde_json::from_str(block).unwrap()
}

#[test]
fn published_query_and_configuration_examples_deserialize() {
    let mcp = guide_json(1);
    let query: PhysicsQuery = serde_json::from_value(mcp["args"]["query"].clone()).unwrap();
    let mut w = Physics::default();
    put(&mut w, "wall", solid(cube(0.1, 1., 1.)), [2., 1., 0.]);
    let hits = w.query(&Terrain::default(), &query).unwrap();
    assert_eq!(hits[0].id, "wall");
    let queries: BTreeMap<String, PhysicsQuery> = serde_json::from_value(guide_json(2)).unwrap();
    assert!(w.query(&Terrain::default(), &queries["nearby"]).is_ok());
    let sweep = w.query(&Terrain::default(), &queries["corridor"]).unwrap();
    near(sweep[0].distance, 1.65, 0.001);
    let config: PhysicsConfig = serde_json::from_value(guide_json(3)).unwrap();
    config.validate().unwrap();
    let action: BodyAction = serde_json::from_value(guide_json(4)).unwrap();
    assert!(matches!(action, BodyAction::Wheel(_)));
}

#[test]
fn published_joint_and_ragdoll_examples_deserialize() {
    let config: PhysicsConfig = serde_json::from_value(guide_json(5)).unwrap();
    config.validate().unwrap();
    let kinds = config.joints.iter().map(|j| &j.kind).collect::<Vec<_>>();
    assert!(matches!(kinds[0], JointKind::Hinge { limits: Some(_), spring: Some(_), .. }));
    assert!(matches!(kinds[1], JointKind::Slider { limits: Some(_), .. }));
    assert!(matches!(kinds[2], JointKind::ConeTwist { twist: Some(_), .. }));
    assert!(matches!(kinds[3], JointKind::Distance { spring: Some(_), .. }));
    let item = guide_json(6);
    let bones: Vec<ragdoll::Bone> = serde_json::from_value(item["bones"].clone()).unwrap();
    let options: ragdoll::Options = serde_json::from_value(item["options"].clone()).unwrap();
    let doll = ragdoll::Ragdoll::assemble(&bones, &options).unwrap();
    assert_eq!(doll.parts.len(), 6);
    assert_eq!(doll.joints.len(), 5);
    assert_eq!(doll.joints[0].id.as_deref().map(|id| id.starts_with("hero.")), Some(true));
    let linked: PhysicsConfig = serde_json::from_value(guide_json(7)).unwrap();
    linked.validate().unwrap();
    assert_eq!((linked.ragdolls[0].actor.as_str(), linked.ragdolls[0].parts[0].body.as_str()), ("hero", "hero.Hips"));
}

fn scripted_run(script: &str) -> crate::Run {
    use serde_json::json;
    let ops = guide_json(0);
    let mut entities = vec![json!({"id":"opening","name":"Opening","components":{
        "Transform":{"translation":[0,3,6]},"Camera":{"target":[0,0,0],"fov":52}
    }})];
    for op in ops.as_array().unwrap().iter().skip(2) {
        assert_eq!(op["op"], "create");
        let mut components = op["components"].clone();
        components["Transform"] = json!({"translation":op["at"]});
        entities.push(json!({"id":op["id"],"name":op["id"],"components":components}));
    }
    let project: crate::Project = serde_json::from_value(json!({
        "game":{"schema":1,"scene":"stage","id":"motion","name":"Motion test","seed":81,
            "tickLimit":600,"rules":"logic","environment":{},
            "terrain":ops[0]["value"],"play":ops[1]["value"]},
        "scripts":{"logic":script},
        "scene":{"schema":1,"scene":"stage","entities":entities}
    }))
    .unwrap();
    crate::Run::new(&project, &crate::cook_rules(script).unwrap(), 81, 0).unwrap()
}

#[test]
fn psychoscript_actions_queries_contacts_and_restore() {
    let script = GUIDE
        .split("```js\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let mut run = scripted_run(script);
    run.control(serde_json::json!({"moveX":1})).unwrap();
    run.advance(60).unwrap();
    let game = run.state.play.as_ref().unwrap();
    assert_eq!(game.state["entries"], 1);
    assert_eq!(game.state["barrier"], "wall");
    assert_eq!(game.state["blocked"], true);
    near(
        game.physics.pose("runner").unwrap().translation[0],
        1.65,
        0.001,
    );
    run.advance(81).unwrap();
    let saved = run.recording();
    run.advance(120).unwrap();
    let digest = run.state.digest();
    let game = run.state.play.as_ref().unwrap();
    assert_eq!(game.state["entries"], 1);
    assert_eq!(game.state["barrier"], "wall");
    assert_eq!(game.state["blocked"], true);
    near(
        game.physics.pose("runner").unwrap().translation[0],
        1.65,
        0.001,
    );
    assert_eq!(
        run.events
            .iter()
            .filter(|e| e.kind == "trigger.begin")
            .count(),
        1
    );
    assert!(run.events.iter().any(|e| e.kind == "trigger.end"));
    run.seek(124).unwrap();
    run.advance(137).unwrap();
    assert_eq!(digest, run.state.digest());
    run.restore(&saved).unwrap();
    run.advance(120).unwrap();
    assert_eq!(digest, run.state.digest());
    run.control(serde_json::json!({"moveX":-1})).unwrap();
    run.advance(10).unwrap();
    assert_ne!(digest, run.state.digest());
}

#[test]
fn scripted_rotation_and_controller_work_in_one_change() {
    let mut run = scripted_run(
        r#"
        function step(f) {
          const move = {type:"moveAndSlide",value:{displacement:[0.05,0,0]}}
          return {actors:{runner:{rotation:[0,0.6,0,0.8], actions:[move]}}}
        }
        return {step}
    "#,
    );
    run.advance(4).unwrap();
    let runner = run
        .state
        .play
        .as_ref()
        .unwrap()
        .physics
        .pose("runner")
        .unwrap();
    near(runner.translation[0], 0.2, 0.0001);
    near(runner.rotation[1], 0.6, 0.0001);
    assert!(runner.grounded && runner.movement.is_some());
}

#[test]
fn malformed_scripted_action_rolls_back_the_whole_tick() {
    let mut run = scripted_run(
        r#"
        function step(f) {
          if (f.tick === 1) return {}
          return {state:{committed:true},actors:{
            ball:{impulse:[1,3,0]},runner:{actions:[{type:"moveAndSlide",value:{stepHeight:8}}]}
          }}
        }
        return {step}
    "#,
    );
    run.step().unwrap();
    let before = run.state.clone();
    assert!(run.step().is_err());
    assert_eq!(run.state, before);
}

#[test]
fn leaving_a_flat_patch_can_still_hit_a_rising_terrain_brush() {
    let mut w = Physics::default();
    put(&mut w, "walker", walker(), [0., 0.9, 0.]);
    let mut t = Terrain::default();
    t.brushes.push(crate::terrain::Brush {
        center: [1.5, 0.],
        radius: 1.,
        core: 0.4,
        add: 1.,
        level: None,
    });
    let result = walk(
        &mut w,
        &t,
        CharacterMove {
            displacement: [3., 0., 0.],
            max_slope_degrees: 20.,
            ..Default::default()
        },
    );
    assert!(result.blocked && result.translation[0] < 1.5, "{result:?}");
    t.brushes[0].add = f32::NAN;
    let before = w.clone();
    assert!(w.step(&t, 0.).is_err());
    assert_eq!(w, before);
}

#[test]
fn randomized_convex_sweeps_are_symmetric_and_bound_sampled_overlaps() {
    use super::geometry::{Collider, Motion};
    let shapes = [sphere(0.35), capsule(0.22, 0.5), cube(0.5, 0.2, 0.33)];
    let mut seed = 8511u32;
    let mut random = || {
        seed = crate::mix(seed);
        f64::from(seed) / f64::from(u32::MAX) * 2. - 1.
    };
    for i in 0..1440 {
        let start = Collider {
            shape: &shapes[i % 3],
            tree: None,
            hull: None,
            p: dvec3(-3., random(), random()),
            q: Q::from_scaled_axis(dvec3(random(), random(), random()) * 2.),
        };
        let end = Collider {
            shape: &shapes[(i / 3) % 3],
            tree: None,
            hull: None,
            p: V::ZERO,
            q: Q::from_scaled_axis(dvec3(random(), random(), random()) * 2.),
        };
        let mut a = Motion {
            collider: start,
            travel: dvec3(6., 0., 0.),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let mut b = Motion::still(end);
        if i >= 360 {
            a.spin = dvec3(random(), random(), random()) * 1.5;
            b.spin = dvec3(random(), random(), random()) * 1.5;
            b.travel = dvec3(random(), random(), random()) * 0.6;
        }
        let cast = geometry::cast(a, b, |_| true);
        let reverse = geometry::cast(b, a, |_| true);
        assert_eq!(cast.is_some(), reverse.is_some(), "case {i}");
        if let (Some(hit), Some(back)) = (cast, reverse) {
            assert!((hit.fraction - back.fraction).abs() < 1e-6, "case {i}");
            assert!(hit.contact.n.dot(back.contact.n) < -0.999, "case {i}");
            assert!(
                geometry::contacts(a.at(hit.fraction), b.at(hit.fraction), 1e-5)
                    .deepest()
                    .is_some(),
                "case {i}"
            );
        }
        for j in 0..=48 {
            let t = j as f64 / 48.;
            if geometry::contacts(a.at(t), b.at(t), 0.).deepest().is_some() {
                assert!(
                    cast.is_some_and(|h| h.fraction <= t + 1e-6),
                    "case {i}: {start:?} -> {end:?}"
                );
                break;
            }
        }
    }
}

#[test]
fn motor_torque_budget_and_local_joint_anchors() {
    let mut w = joint_world(JointKind::Hinge {
        axis_a: [0., 1., 0.],
        axis_b: [0., 1., 0.],
        motor_speed: 12.,
        max_torque: 0.16,
        limits: None,
        spring: None,
    });
    run(&mut w, &void(), 1);
    near(
        w.pose("bob").unwrap().angular_velocity[1],
        0.16 / 0.016 / 60.,
        0.0001,
    );

    let joint = Joint {
        id: None,
        a: "pin".into(),
        b: "bar".into(),
        anchor_a: [0.; 3],
        anchor_b: [0., 0.5, 0.],
        kind: JointKind::Ball,
        contacts: false,
        ..Joint::default()
    };
    let mut w = Physics::new(PhysicsConfig {
        joints: vec![joint],
        ..Default::default()
    })
    .unwrap();
    put(&mut w, "bar", body(cube(0.1, 0.5, 0.1)), [0., -0.5, 0.]);
    put(&mut w, "pin", solid(sphere(0.2)), [0.; 3]);
    w.apply(
        "bar",
        BodyAction::ImpulseAt {
            impulse: [0.5, 0., 0.],
            point: [0., -1., 0.],
        },
    )
    .unwrap();
    for _ in 0..200 {
        run(&mut w, &void(), 1);
        let p = w.pose("bar").unwrap();
        let tip = vec(p.translation) + quat(p.rotation) * V::Y * 0.5;
        assert!(tip.length() < 0.001, "{tip:?}");
    }
}

#[test]
fn dynamic_suspension_reacts_on_the_contacted_surface() {
    let mut w = free();
    put(
        &mut w,
        "cart",
        Body {
            mass: 10.,
            ..body(cube(0.2, 0.05, 0.2))
        },
        [0., 0.55, 0.],
    );
    put(
        &mut w,
        "raft",
        Body {
            mass: 20.,
            ..body(cube(1., 0.1, 1.))
        },
        [0., -0.1, 0.],
    );
    let wheel = Wheel {
        stiffness: 100.,
        damping: 2.,
        drive: 2.,
        ..Default::default()
    };
    w.apply("cart", BodyAction::Wheel(wheel)).unwrap();
    run(&mut w, &void(), 1);
    let p = w.pose("cart").unwrap();
    assert_eq!(p.wheels[0].hit.as_ref().unwrap().id, "raft");
    let total = vec(p.velocity) * 10. + vec(w.pose("raft").unwrap().velocity) * 20.;
    assert!(total.length() < 0.00003, "{total:?}");
}

#[test]
fn static_friction_supports_a_locked_body_on_a_ramp() {
    let q = Q::from_rotation_z(0.3);
    let mut w = Physics::default();
    let ramp = Body {
        friction: 0.9,
        ..solid(cube(4., 0.2, 2.))
    };
    w.insert("ramp", &ramp, [0.; 3], q.to_array().map(|x| x as f32))
        .unwrap();
    let p = q * V::Y * 0.4;
    put(
        &mut w,
        "slider",
        Body {
            lock_rotation: true,
            friction: 1.,
            ..body(sphere(0.2))
        },
        arr(p),
    );
    run(&mut w, &void(), 120);
    let pos = w.pose("slider").unwrap();
    assert!(vec(pos.translation).distance(p) < 0.001, "{pos:?}");
    assert!(pos.sleeping && pos.grounded);
}

#[test]
fn freely_spinning_thin_solids_keep_their_energy() {
    for shape in [
        cube(0.01, 1.5, 0.01),
        cube(0.01, 1.5, 0.02),
        capsule(0.015, 1.5),
    ] {
        let mut w = free();
        put(
            &mut w,
            "rotor",
            Body {
                angular_velocity: [4., 8., 2.],
                ..body(shape)
            },
            [0.; 3],
        );
        let tensor = motion::inertia(w.body("rotor").unwrap());
        let measure = |w: &Physics| {
            let p = w.pose("rotor").unwrap();
            let spin = vec(p.angular_velocity);
            let l = motion::transform_tensor(quat(p.rotation), tensor, spin);
            (spin.dot(l) * 0.5, l)
        };
        let (energy, l) = measure(&w);
        run(&mut w, &void(), 1200);
        let (after, momentum) = measure(&w);
        assert!(
            (energy - after).abs() / energy < 0.005 && momentum.distance(l) < 0.002,
            "{energy}->{after}, {l:?}->{momentum:?}"
        );
    }
}

#[test]
fn frozen_batch_index_matches_linear_queries_and_filters() {
    let mut physics = Physics::default();
    let terrain = Terrain::default();
    let q = ray([0., 30., 0.], [0., -1., 0.]);
    assert_eq!(
        physics.query_index().query(&terrain, &q),
        physics.query(&terrain, &q)
    );
    for i in 0..512 {
        let shape = match i % 4 {
            0 => mesh(),
            1 => sphere(0.8),
            2 => cube(0.5, 1., 0.9),
            _ => capsule(0.3, 0.6),
        };
        let b = Body {
            sensor: i % 13 == 0,
            enabled: i % 17 != 0,
            layer: 1 << (i % 7),
            ..solid(shape)
        };
        physics
            .insert(
                &format!("item{i}"),
                &b,
                [
                    ((i * 17) % 19) as f32 - 9.,
                    (i % 5) as f32,
                    (i / 19) as f32 - 12.,
                ],
                q_y(i as f64 * 0.128),
            )
            .unwrap();
    }
    let index = physics.query_index();
    for i in 0..64 {
        let origin = [(i % 15) as f32 - 7., 6., (i % 18) as f32 - 9.];
        let filter = QueryFilter {
            ignore: Some(format!("item{}", i * 7)),
            sensors: i % 2 == 0,
            limit: i % 10 + 1,
            mask: if i % 3 == 0 { 7 } else { u32::MAX },
            terrain: i % 5 == 0,
            ..Default::default()
        };
        let queries = [
            PhysicsQuery::Ray {
                origin,
                direction: [0.1, -1., 0.2],
                distance: 15.,
                filter: filter.clone(),
            },
            PhysicsQuery::Overlap {
                shape: sphere(1.),
                translation: [origin[0], 2., origin[2]],
                rotation: IDENTITY,
                filter: filter.clone(),
            },
            PhysicsQuery::Sweep {
                shape: cube(0.15, 0.6, 0.1),
                translation: origin,
                rotation: q_y(i as f64 * 0.23),
                displacement: [1., -10., 1.],
                filter,
            },
        ];
        for q in queries {
            assert_eq!(index.query(&terrain, &q), physics.query(&terrain, &q))
        }
    }
}

#[test]
fn frame_query_bounds_scale_with_local_hits_in_a_sparse_scene() {
    let mut p = Physics::default();
    let t = void();
    for i in 0..1024 {
        let at = [(i % 32) as f32 * 3., 0., (i / 32) as f32 * 3.];
        put(&mut p, &format!("item{i}"), solid(cube(0.5, 0.5, 0.5)), at);
    }
    let cache = FrameQueries::default();
    cache.expect(64);
    for i in 0..64 {
        let x = (i % 32) as f32 * 3.;
        let z = ((i * 17) % 32) as f32 * 3.;
        let query = ray([x, 5., z], [0., -1., 0.]);
        let hits = cache.cast(&p, &t, &query).unwrap();
        assert_eq!(hits, p.query(&t, &query).unwrap());
        assert_eq!(hits.len(), 1);
    }
    let stats = cache.stats();
    assert_eq!(stats.builds, 1);
    assert_eq!(stats.scans, 64);
    assert_eq!(stats.full_scan, 65536);
    assert_eq!(stats.candidates, 64);
    assert!(stats.bounds_tests < 2048, "{stats:?}");

    // The tree of what is fixed stays for the next frame, until some of it changes.
    let down = |x: f32, z: f32| ray([x, 5., z], [0., -1., 0.]);
    let check = |p: &Physics, x: f32, z: f32, hit: Option<&str>| {
        let cache = FrameQueries::default();
        cache.expect(64);
        let hits = cache.cast(p, &t, &down(x, z)).unwrap();
        assert_eq!(hits, p.query(&t, &down(x, z)).unwrap());
        assert_eq!(hits, p.query_index().query(&t, &down(x, z)).unwrap());
        assert_eq!(hits.first().map(|h| h.id.as_str()), hit);
    };
    let before = p.clone();
    p.apply("item0", BodyAction::Enabled(false)).unwrap();
    check(&p, 0., 0., None);
    p.apply("item1", BodyAction::Teleport { translation: [-9., 0., 0.], rotation: IDENTITY }).unwrap();
    check(&p, 3., 0., None);
    check(&p, -9., 0., Some("item1"));
    put(&mut p, "new", solid(cube(0.5, 0.5, 0.5)), [-20., 0., 0.]);
    check(&p, -20., 0., Some("new"));
    check(&before, 3., 0., Some("item1"));
    check(&before, -20., 0., None);
}

#[test]
fn cached_character_queries_include_pending_kinematic_targets() {
    let mut p = Physics::default();
    for i in 0..48 {
        put(
            &mut p,
            &format!("far{i}"),
            solid(cube(0.3, 0.3, 0.3)),
            [10. + i as f32, 0., 0.],
        );
    }
    let mover = Body {
        kind: BodyKind::Kinematic,
        ..body(capsule(0.25, 0.5))
    };
    let wall = Body {
        kind: BodyKind::Kinematic,
        ..body(cube(0.25, 1., 1.))
    };
    put(&mut p, "A", mover, [0., 0.75, 0.]);
    put(&mut p, "wall", wall, [1., 0.8, -7.]);
    p.apply(
        "wall",
        BodyAction::KinematicTarget {
            translation: [1., 0.8, 0.],
            rotation: IDENTITY,
        },
    )
    .unwrap();
    let cache = FrameQueries::default();
    cache.expect(8);
    let t = Terrain::default();
    let move_a = CharacterMove {
        displacement: [1., 0., 0.],
        ..Default::default()
    };
    let before = p.move_and_slide(&t, "A", &move_a).unwrap();
    let indexed = p.move_with_cache(&t, "A", &move_a, Some(&cache)).unwrap();
    assert_eq!(before, indexed);
    assert!(indexed.blocked && indexed.hits.iter().any(|h| h.id == "wall"));
    let q = ray([1., 4., -7.], [0., -1., 0.]);
    let hits = cache.cast(&p, &t, &q).unwrap();
    assert_eq!(hits, p.query(&t, &q).unwrap());
    assert_eq!(hits[0].id, "wall");
    assert_eq!(cache.stats().builds, 1);
}
#[path = "memory_tests.rs"]
mod memory_tests;
#[path = "rest_tests.rs"]
mod rest_tests;
#[path = "groups_tests.rs"]
mod groups_tests;
#[path = "level_tests.rs"]
mod level_tests;
#[path="mass_tests.rs"]
mod mass_tests;
#[path = "inertia_tests.rs"]
mod inertia_tests;
#[path = "lock_tests.rs"]
mod lock_tests;
#[path = "joint_tests.rs"]
mod joint_tests;
#[path = "joint_load_tests.rs"]
mod joint_load_tests;
#[path = "joint_break_tests.rs"]
mod joint_break_tests;
#[path = "ragdoll_tests.rs"]
mod ragdoll_tests;
#[path = "hit_query_tests.rs"]
mod hit_query_tests;
#[path = "hit_region_tests.rs"]
mod hit_region_tests;
#[path = "box3d_tests.rs"]
mod box3d_tests;

#[test]
fn a_box_with_a_center_says_how_to_move_it() {
    let read = |shape: serde_json::Value| serde_json::from_value::<Body>(serde_json::json!({"kind":"static","shape":shape}));
    for shape in [
        serde_json::json!({"type":"box","halfExtents":[1, 1, 1],"center":[0, 1, 0]}),
        serde_json::json!({"type":"capsule","radius":1,"halfHeight":1,"center":[0, 1, 0]}),
    ] {
        let text = read(shape).unwrap_err().to_string();
        assert!(text.contains("child entity") && text.contains("convex"), "{text}");
    }
    let other = read(serde_json::json!({"type":"box","halfExtent":[1, 1, 1]})).unwrap_err().to_string();
    assert!(other.contains("halfExtent") && !other.contains("child entity"), "{other}");
    assert!(read(serde_json::json!({"type":"cylinder","radius":1,"halfHeight":1,"center":[0, 1, 0]})).is_ok());
}
