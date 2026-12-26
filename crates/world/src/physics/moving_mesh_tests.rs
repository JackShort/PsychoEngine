//! Meshes on kinematic bodies: validation, contacts while the mesh moves,
//! casts against translating and turning meshes, queries, the character
//! controller and restore.
use super::super::geometry::{self, Collider, Motion};
use super::super::*;
use crate::{Landform, Terrain};

fn void() -> Terrain {
    Terrain {
        form: Landform::Void,
        ..Default::default()
    }
}
/// A square in local XZ at height y, as two triangles.
fn quad(half: f32, y: f32) -> Shape {
    Shape::Mesh {
        vertices: vec![[-half, y, -half], [half, y, -half], [half, y, half], [-half, y, half]],
        triangles: vec![[0, 1, 2], [2, 3, 0]],
    }
}
/// A vertical plate along local +X from the hub, as two triangles.
fn blade() -> Shape {
    Shape::Mesh {
        vertices: vec![[0.2, -0.5, 0.], [2., -0.5, 0.], [2., 0.5, 0.], [0.2, 0.5, 0.]],
        triangles: vec![[0, 1, 2], [2, 3, 0]],
    }
}
fn body(shape: Shape) -> Body {
    Body {
        shape,
        ..Default::default()
    }
}
fn kinematic(shape: Shape) -> Body {
    Body {
        kind: BodyKind::Kinematic,
        ..body(shape)
    }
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
fn free() -> Physics {
    Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        ..Default::default()
    })
    .unwrap()
}
fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} != {b} (tolerance {tolerance})");
}
fn turn_y(angle: f64) -> [f32; 4] {
    Q::from_rotation_y(angle).to_array().map(|v| v as f32)
}
fn random(seed: &mut u32) -> f64 {
    *seed = crate::mix(*seed);
    f64::from(*seed) / f64::from(u32::MAX) * 2. - 1.
}

#[test]
fn only_dynamic_meshes_and_mesh_walkers_are_rejected() {
    let error = body(quad(1., 0.)).validate().unwrap_err();
    assert!(error.contains("static or kinematic"), "{error}");
    let mut w = Physics::default();
    assert!(w.insert("loose", &body(quad(1., 0.)), [0.; 3], IDENTITY).is_err());
    kinematic(quad(1., 0.)).validate().unwrap();
    put(&mut w, "deck", kinematic(quad(1., 0.)), [0.; 3]);
    let before = w.clone();
    let error = w
        .apply("deck", BodyAction::MoveAndSlide(CharacterMove::default()))
        .unwrap_err();
    assert!(error.contains("cannot sweep a mesh"), "{error}");
    assert_eq!(w, before);
    // A kinematic mesh still cannot take dynamic mass properties.
    assert!(
        Body {
            center_of_mass: [0.1, 0., 0.],
            ..kinematic(quad(1., 0.))
        }
        .validate()
        .is_err()
    );
}

#[test]
fn a_moving_mesh_wakes_lifts_and_carries_resting_bodies() {
    let mut w = Physics::default();
    put(
        &mut w,
        "lift",
        Body {
            friction: 1.,
            ..kinematic(quad(2., 0.1))
        },
        [0.; 3],
    );
    put(
        &mut w,
        "rider",
        Body {
            lock_rotation: true,
            friction: 1.,
            ..body(Shape::Box {
                half_extents: [0.2, 0.5, 0.2],
            })
        },
        [0., 0.6, 0.],
    );
    run(&mut w, &void(), 90);
    let p = w.pose("rider").unwrap();
    assert!(p.sleeping, "{p:?}");
    assert_eq!(p.support.as_deref(), Some("lift"));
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
        if i == 2 {
            assert!(!w.pose("rider").unwrap().sleeping);
        }
    }
    let p = w.pose("rider").unwrap();
    assert_eq!(p.support.as_deref(), Some("lift"));
    near(p.translation[1].into(), 1.1, 0.002);
    assert!(p.translation[0] > 0.9, "{p:?}");
    // The deck turns a quarter turn about its centre and the rider turns
    // with it on friction alone.
    for i in 1..=60 {
        w.apply(
            "lift",
            BodyAction::KinematicTarget {
                translation: [1., 0.5, 0.],
                rotation: turn_y(std::f64::consts::FRAC_PI_2 * f64::from(i) / 60.),
            },
        )
        .unwrap();
        run(&mut w, &void(), 1);
    }
    let p = w.pose("rider").unwrap();
    assert_eq!(p.support.as_deref(), Some("lift"));
    near(p.translation[1].into(), 1.1, 0.002);
    let offset = vec(p.translation) - dvec3(1., 1.1, 0.);
    assert!(offset.length() < 0.05, "{p:?}");
}

#[test]
fn a_turning_mesh_paddle_pushes_a_ball() {
    let mut w = free();
    put(&mut w, "paddle", kinematic(blade()), [0.; 3]);
    put(
        &mut w,
        "ball",
        body(Shape::Sphere { radius: 0.2 }),
        [1.2, 0., -0.8],
    );
    for i in 1..=60 {
        w.apply(
            "paddle",
            BodyAction::KinematicTarget {
                translation: [0.; 3],
                rotation: turn_y(std::f64::consts::FRAC_PI_2 * f64::from(i) / 60.),
            },
        )
        .unwrap();
        run(&mut w, &void(), 1);
        // The ball is never left inside the plate.
        let paddle = w.0.bodies.get("paddle").unwrap();
        let ball = w.0.bodies.get("ball").unwrap();
        let patch = geometry::contacts(Collider::from_entry(ball), Collider::from_entry(paddle), 0.);
        assert!(patch.deepest().is_none_or(|c| c.gap > -0.02), "tick {i}: {:?}", patch.deepest());
    }
    let p = w.pose("ball").unwrap();
    // Pushed along the turning direction of the arm, which sweeps +X to -Z.
    assert!(p.velocity[2] < -0.5, "{p:?}");
    assert!(p.translation[2] < -1., "{p:?}");
}

fn shapes() -> Vec<Shape> {
    vec![
        Shape::Sphere { radius: 0.25 },
        Shape::Sphere { radius: 0. },
        Shape::Box {
            half_extents: [0.3, 0.15, 0.2],
        },
        Shape::Capsule {
            radius: 0.15,
            half_height: 0.3,
        },
        Shape::Cylinder {
            radius: 0.2,
            half_height: 0.25,
            center: [0.; 3],
            axis: [0., 1., 0.],
        },
        Shape::Convex {
            vertices: vec![[0., 0.3, 0.], [0.3, -0.2, 0.2], [-0.3, -0.2, 0.2], [0., -0.2, -0.3]],
            triangles: vec![[0, 1, 3], [0, 3, 2], [0, 2, 1], [1, 2, 3]],
        },
    ]
}

fn grid() -> Shape {
    let mut vertices = vec![];
    let mut triangles = vec![];
    for j in 0..5u16 {
        for i in 0..5u16 {
            let bump = f32::from((i * 7 + j * 3) % 5) * 0.08;
            vertices.push([f32::from(i) * 0.5 - 1., bump, f32::from(j) * 0.5 - 1.]);
        }
    }
    for j in 0..4u16 {
        for i in 0..4u16 {
            let k = |i: u16, j: u16| j * 5 + i;
            triangles.push([k(i, j), k(i, j + 1), k(i + 1, j)]);
            triangles.push([k(i + 1, j), k(i, j + 1), k(i + 1, j + 1)]);
        }
    }
    Shape::Mesh {
        vertices,
        triangles,
    }
}

fn mesh_collider<'a>(body: &'a mesh::SharedBody, p: V, q: Q) -> Collider<'a> {
    Collider {
        shape: &body.shape,
        tree: body.tree(),
        hull: None,
        p,
        q,
    }
}

/// The deepest witness of a pair within 10 µm of touching.
fn depth(a: Collider, b: Collider) -> Option<f64> {
    geometry::contacts(a, b, 1e-5).deepest().map(|c| c.gap)
}

#[test]
fn casts_against_a_translating_mesh_take_the_relative_motion() {
    // No other test has this mesh. One that built the same tree meanwhile would replace it.
    let lifted = |by: f32| {
        let mut shape = grid();
        if let Shape::Mesh { vertices, .. } = &mut shape {
            vertices[0][1] += by;
        }
        shape
    };
    let target = mesh::SharedBody::new(kinematic(lifted(0.0005))).unwrap();
    // Bodies with the same mesh share its tree, and others do not.
    let again = mesh::SharedBody::new(Body { friction: 0.3, ..kinematic(lifted(0.0005)) }).unwrap();
    assert!(std::ptr::eq(target.tree().unwrap(), again.tree().unwrap()));
    let other = mesh::SharedBody::new(kinematic(lifted(0.001))).unwrap();
    assert!(!std::ptr::eq(target.tree().unwrap(), other.tree().unwrap()));
    let shapes = shapes();
    let hulls = shapes.iter().map(|s| convex::prepare(s).unwrap()).collect::<Vec<_>>();
    let mut seed = 91u32;
    let mut hits = 0;
    let mut later = 0;
    for case in 0..300 {
        let k = case % shapes.len();
        let start = dvec3(random(&mut seed) * 0.8, 1.2 + random(&mut seed) * 0.3, random(&mut seed) * 0.8);
        let a = Motion {
            collider: Collider {
                shape: &shapes[k],
                tree: None,
                hull: hulls[k].as_deref(),
                p: start,
                q: Q::from_scaled_axis(dvec3(random(&mut seed), random(&mut seed), random(&mut seed))),
            },
            travel: dvec3(random(&mut seed) * 0.5, -1.5 + random(&mut seed) * 0.3, random(&mut seed) * 0.5),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let b = Motion {
            collider: mesh_collider(&target, dvec3(0., random(&mut seed) * 0.2, 0.), Q::from_rotation_x(0.2 * random(&mut seed))),
            travel: dvec3(random(&mut seed), 0.6 + random(&mut seed) * 0.4, random(&mut seed)),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let cast = geometry::cast(a, b, |_| true);
        let reverse = geometry::cast(b, a, |_| true);
        assert_eq!(cast.is_some(), reverse.is_some(), "case {case}");
        if let (Some(hit), Some(back)) = (cast, reverse) {
            hits += 1;
            later += usize::from(hit.fraction > 0.);
            assert_eq!(hit.fraction, back.fraction, "case {case}");
            assert_eq!(hit.contact.n, -back.contact.n, "case {case}");
            // The reported point lies on the mesh where it is at that time.
            let at = b.at(hit.fraction);
            let on = hit.contact.on_b();
            let local = at.q.conjugate() * (on - at.p);
            let Shape::Mesh { vertices, triangles } = &target.shape else { unreachable!() };
            let nearest = triangles
                .iter()
                .map(|t| {
                    let [p, q, r] = t.map(|i| vec(vertices[usize::from(i)]));
                    let n = (q - p).cross(r - p).normalize();
                    (local - p).dot(n).abs()
                })
                .fold(f64::INFINITY, f64::min);
            assert!(nearest < 1e-6, "case {case}: {nearest}");
            assert!(depth(a.at(hit.fraction), at).is_some_and(|g| g <= 1e-5), "case {case}");
            for j in (1..12).filter(|_| hit.fraction > 0.) {
                let t = hit.fraction * f64::from(j) / 12.;
                assert!(depth(a.at(t), b.at(t)).is_none_or(|g| g > -1e-6), "case {case} at {t}");
            }
        }
        for j in 0..=48 {
            let t = f64::from(j) / 48.;
            if depth(a.at(t), b.at(t)).is_some_and(|g| g < 0.) {
                assert!(cast.is_some_and(|h| h.fraction <= t + 1e-6), "case {case} at {t}");
                break;
            }
        }
    }
    assert!(hits > 250 && later > 250, "{hits} {later}");
}

#[test]
fn casts_against_a_turning_mesh_never_pass_a_sampled_overlap() {
    let meshes = [blade(), grid()]
        .map(|m| mesh::SharedBody::new(kinematic(m)).unwrap());
    let shapes = shapes();
    let hulls = shapes.iter().map(|s| convex::prepare(s).unwrap()).collect::<Vec<_>>();
    let mut seed = 4u32;
    let mut hits = 0;
    let mut later = 0;
    for case in 0..800 {
        let target = &meshes[case % 2];
        let k = (case / 2) % shapes.len();
        let around = dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 1.3;
        let a = Motion {
            collider: Collider {
                shape: &shapes[k],
                tree: None,
                hull: hulls[k].as_deref(),
                p: around + dvec3(0., 0.6, 0.) * f64::from(case as u8 % 2),
                q: Q::from_scaled_axis(dvec3(random(&mut seed), random(&mut seed), random(&mut seed))),
            },
            travel: dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 0.6,
            spin: if case % 3 == 0 {
                V::ZERO
            } else {
                dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 1.2
            },
            center: V::ZERO,
        };
        let b = Motion {
            collider: mesh_collider(
                target,
                dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 0.2,
                Q::from_scaled_axis(dvec3(random(&mut seed), random(&mut seed), random(&mut seed))),
            ),
            travel: dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 0.3,
            spin: dvec3(random(&mut seed) * 0.4, 1.5 + random(&mut seed), random(&mut seed) * 0.4),
            center: V::ZERO,
        };
        let cast = geometry::cast(a, b, |_| true);
        let reverse = geometry::cast(b, a, |_| true);
        assert_eq!(cast.map(|h| h.fraction), reverse.map(|h| h.fraction), "case {case}");
        if let Some(hit) = cast {
            hits += 1;
            later += usize::from(hit.fraction > 0.);
            assert!(
                depth(a.at(hit.fraction), b.at(hit.fraction)).is_some_and(|g| g <= 1e-5),
                "case {case}"
            );
            // Nothing overlaps before a later time of impact.
            for j in (1..24).filter(|_| hit.fraction > 0.) {
                let t = hit.fraction * f64::from(j) / 24.;
                assert!(depth(a.at(t), b.at(t)).is_none_or(|g| g > -1e-6), "case {case} at {t}");
            }
        }
        for j in 0..=96 {
            let t = f64::from(j) / 96.;
            if depth(a.at(t), b.at(t)).is_some_and(|g| g < 0.) {
                assert!(cast.is_some_and(|h| h.fraction <= t + 1e-6), "case {case} at {t}");
                break;
            }
        }
    }
    assert!(hits > 150 && later > 100, "{hits} {later}");
}

#[test]
fn ccd_bodies_do_not_tunnel_through_moving_meshes() {
    // A thin wall closes at 20 m/s on a small ball flying at 100 m/s.
    let wall = Shape::Mesh {
        vertices: vec![[0., -2., -2.], [0., 2., -2.], [0., 2., 2.], [0., -2., 2.]],
        triangles: vec![[0, 1, 2], [2, 3, 0]],
    };
    let mut w = free();
    put(
        &mut w,
        "wall",
        Body {
            velocity: [20., 0., 0.],
            ..kinematic(wall)
        },
        [0.; 3],
    );
    put(
        &mut w,
        "ball",
        Body {
            ccd: true,
            velocity: [-100., 0., 0.],
            ..body(Shape::Sphere { radius: 0.05 })
        },
        [3., 0.1, 0.],
    );
    run(&mut w, &void(), 6);
    let wall_x = w.pose("wall").unwrap().translation[0];
    let p = w.pose("ball").unwrap();
    assert!(p.translation[0] > wall_x && p.velocity[0] > 0., "{p:?} wall {wall_x}");
    // A fast paddle meets a resting ball it would otherwise step over.
    let mut w = free();
    put(
        &mut w,
        "paddle",
        Body {
            ccd: true,
            angular_velocity: [0., 30., 0.],
            ..kinematic(blade())
        },
        [0.; 3],
    );
    put(
        &mut w,
        "ball",
        body(Shape::Sphere { radius: 0.08 }),
        [1.5, 0., -1.],
    );
    run(&mut w, &void(), 6);
    let p = w.pose("ball").unwrap();
    assert!(vec(p.velocity).length() > 1., "{p:?}");
    let paddle = w.0.bodies.get("paddle").unwrap();
    let ball = w.0.bodies.get("ball").unwrap();
    assert!(
        depth(Collider::from_entry(ball), Collider::from_entry(paddle)).is_none_or(|g| g > -0.02)
    );
}

#[test]
fn queries_and_the_controller_follow_a_kinematic_mesh() {
    let mut w = Physics::default();
    put(
        &mut w,
        "walker",
        Body {
            kind: BodyKind::Kinematic,
            ccd: true,
            ..body(Shape::Capsule {
                radius: 0.3,
                half_height: 0.6,
            })
        },
        [1., 1., 0.],
    );
    put(&mut w, "platform", kinematic(quad(3., 0.1)), [0.; 3]);
    w.apply(
        "platform",
        BodyAction::KinematicTarget {
            translation: [1., 0.4, 0.],
            rotation: turn_y(std::f64::consts::FRAC_PI_2),
        },
    )
    .unwrap();
    let request = CharacterMove::default();
    let preview = w.move_and_slide(&void(), "walker", &request).unwrap();
    w.apply("walker", BodyAction::MoveAndSlide(request)).unwrap();
    run(&mut w, &void(), 1);
    let m = w.pose("walker").unwrap().movement.clone().unwrap();
    assert_eq!(m, preview);
    assert_eq!(m.support.as_deref(), Some("platform"));
    near(m.translation[0].into(), 1., 0.001);
    near(m.translation[1].into(), 1.4, 0.001);
    near(m.translation[2].into(), -1., 0.001);
    // A ray finds the deck where it now is.
    let hits = w
        .query(
            &void(),
            &PhysicsQuery::Ray {
                origin: [-1.5, 3., 2.],
                direction: [0., -1., 0.],
                distance: 10.,
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(hits[0].id, "platform");
    near(hits[0].point[1].into(), 0.5, 1e-5);
}

#[test]
fn kinematic_meshes_restore_and_replay_identically() {
    let mut w = Physics::default();
    put(
        &mut w,
        "paddle",
        Body {
            ccd: true,
            angular_velocity: [0., 2., 0.],
            ..kinematic(blade())
        },
        [0., 0.5, 0.],
    );
    put(
        &mut w,
        "deck",
        Body {
            velocity: [0.3, 0., 0.],
            ..kinematic(grid())
        },
        [3., 0.2, 0.],
    );
    for i in 0..6 {
        put(
            &mut w,
            &format!("b{i}"),
            Body {
                ccd: i % 2 == 0,
                ..body(shapes()[[0, 2, 3, 4, 5, 0][i]].clone())
            },
            [0.6 + 0.5 * i as f32, 1.5, 0.3 - 0.1 * i as f32],
        );
    }
    let t = Terrain::default();
    run(&mut w, &t, 60);
    let mut restored: Physics = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
    assert_eq!(restored, w);
    run(&mut w, &t, 60);
    run(&mut restored, &t, 60);
    assert_eq!(
        serde_json::to_vec(&restored).unwrap(),
        serde_json::to_vec(&w).unwrap()
    );
}
