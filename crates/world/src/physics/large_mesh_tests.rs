//! Meshes up to the u16 index limit: validation, the flat tree, casts that
//! test only triangles near their path, agreement with a full scan, and
//! bodies, a fast ball and a walker on a large surface.
use super::super::super::geometry::{self, Collider, Motion, TESTED};
use super::super::super::*;
use super::MeshTree;
use crate::{Landform, Terrain};

fn void() -> Terrain {
    Terrain {
        form: Landform::Void,
        ..Default::default()
    }
}
/// A rough grid of n by n cells across 2 * half metres, rising gently along X.
fn field(n: usize, half: f32, rough: f32) -> Shape {
    let mut vertices = Vec::with_capacity((n + 1) * (n + 1));
    for j in 0..=n {
        for i in 0..=n {
            let noise = (crate::mix((i * 7919 + j * 104_729) as u32) % 1000) as f32 / 1000.;
            let u = i as f32 / n as f32;
            let v = j as f32 / n as f32;
            vertices.push([-half + 2. * half * u, rough * noise + 0.1 * u, -half + 2. * half * v]);
        }
    }
    let k = |i: usize, j: usize| (j * (n + 1) + i) as u16;
    let mut triangles = Vec::with_capacity(2 * n * n);
    for j in 0..n {
        for i in 0..n {
            triangles.push([k(i, j), k(i, j + 1), k(i + 1, j)]);
            triangles.push([k(i + 1, j), k(i, j + 1), k(i + 1, j + 1)]);
        }
    }
    Shape::Mesh {
        vertices,
        triangles,
    }
}
fn body(shape: Shape) -> Body {
    Body {
        shape,
        ..Default::default()
    }
}
fn fixed(shape: Shape) -> Body {
    Body {
        kind: BodyKind::Static,
        ..body(shape)
    }
}
fn random(seed: &mut u32) -> f64 {
    *seed = crate::mix(*seed);
    f64::from(*seed) / f64::from(u32::MAX) * 2. - 1.
}
fn shapes() -> Vec<Shape> {
    vec![
        Shape::Sphere { radius: 0. },
        Shape::Sphere { radius: 0.3 },
        Shape::Box {
            half_extents: [0.4, 0.2, 0.3],
        },
        Shape::Capsule {
            radius: 0.2,
            half_height: 0.5,
        },
        Shape::Cylinder {
            radius: 0.3,
            half_height: 0.2,
            center: [0.; 3],
            axis: [0., 1., 0.],
        },
        Shape::Convex {
            vertices: vec![[0., 0.4, 0.], [0.4, -0.2, 0.3], [-0.4, -0.2, 0.3], [0., -0.2, -0.4]],
            triangles: vec![[0, 1, 3], [0, 3, 2], [0, 2, 1], [1, 2, 3]],
        },
    ]
}

#[test]
fn limits_follow_u16_indices() {
    let n = 255;
    let Shape::Mesh {
        vertices,
        mut triangles,
    } = field(n, 100., 0.3)
    else {
        unreachable!()
    };
    // 256 by 256 vertices use every u16 index.
    assert_eq!(vertices.len(), MAX_MESH_VERTICES);
    let k = |i: usize, j: usize| (j * 256 + i) as u16;
    'fill: for j in 0..n {
        for i in 0..n {
            if triangles.len() == MAX_MESH_TRIANGLES {
                break 'fill;
            }
            triangles.push([k(i, j), k(i + 1, j + 1), k(i + 1, j)]);
        }
    }
    assert_eq!(triangles.len(), MAX_MESH_TRIANGLES);
    Shape::Mesh {
        vertices: vertices.clone(),
        triangles: triangles.clone(),
    }
    .validate()
    .unwrap();
    let tree = MeshTree::new(&vertices, &triangles);
    assert!(tree.depth() <= 15, "{}", tree.depth());
    let mut order = tree.order().collect::<Vec<_>>();
    order.sort_unstable();
    assert!(order.into_iter().eq(0..MAX_MESH_TRIANGLES));
    let mut over = triangles.clone();
    over.push([0, 1, 256]);
    let error = Shape::Mesh {
        vertices: vertices.clone(),
        triangles: over,
    }
    .validate()
    .unwrap_err();
    assert!(error.contains("131,072"), "{error}");
    let mut wide = vertices;
    wide.push([0., 5., 0.]);
    assert!(
        Shape::Mesh {
            vertices: wide,
            triangles: vec![[0, 1, 256]],
        }
        .validate()
        .is_err()
    );
}

/// A query shape in motion against a still mesh.
fn motion<'a>(shape: &'a Shape, hull: Option<&'a convex::Hull>, p: V, q: Q, travel: V, spin: V) -> Motion<'a> {
    Motion {
        collider: Collider {
            shape,
            tree: None,
            hull,
            p,
            q,
        },
        travel,
        spin,
        center: V::ZERO,
    }
}

#[test]
fn the_walk_matches_a_full_scan_bit_for_bit() {
    // As large as meshes were before the limit was raised, with steep folds.
    let ground = mesh::SharedBody::new(fixed(field(40, 6., 1.2))).unwrap();
    let shapes = shapes();
    let hulls = shapes.iter().map(|s| convex::prepare(s).unwrap()).collect::<Vec<_>>();
    let mut seed = 17u32;
    let (mut hits, mut misses) = (0, 0);
    for case in 0..500 {
        let k = case % shapes.len();
        let mesh = Collider {
            shape: &ground.shape,
            tree: ground.tree(),
            hull: None,
            p: dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 3.,
            q: Q::from_scaled_axis(dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 0.4),
        };
        let start = mesh.p + dvec3(random(&mut seed) * 6., 1.5 + random(&mut seed), random(&mut seed) * 6.);
        let reach = [0.3, 2., 12.][case % 3];
        let travel = dvec3(random(&mut seed), -0.6 + random(&mut seed) * 0.5, random(&mut seed)) * reach;
        let spin = if case % 4 == 0 {
            dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 1.5
        } else {
            V::ZERO
        };
        let q = Q::from_scaled_axis(dvec3(random(&mut seed), random(&mut seed), random(&mut seed)));
        let a = motion(&shapes[k], hulls[k].as_deref(), start, q, travel, spin);
        let b = Motion::still(mesh);
        // Accept everything, or only floors, as a controller probe would.
        let floors = |h: geometry::Cast| h.contact.n.y > 0.3;
        for filtered in [false, true] {
            let accept = |h| !filtered || floors(h);
            let walk = geometry::cast(a, b, accept);
            let full = geometry::cast_full_scan(a, b, accept);
            assert_eq!(format!("{walk:?}"), format!("{full:?}"), "case {case} {filtered}");
            if walk.is_some() {
                hits += 1;
            } else {
                misses += 1;
            }
        }
    }
    assert!(hits > 400 && misses > 100, "{hits} {misses}");
}

#[test]
fn a_diagonal_ray_skips_misses_within_one_leaf_and_keeps_seam_order() {
    let mut vertices = vec![[-1., 0., -1.], [-1., 0., 1.], [1., 0., -1.], [1., 0., 1.]];
    let mut triangles = vec![[0, 1, 2], [2, 1, 3]];
    for i in 0..6 {
        let x = i as f32 - 6.;
        let n = vertices.len() as u16;
        vertices.extend([[x, 0., 4.], [x, 0., 5.], [x + 1., 0., 4.]]);
        triangles.push([n, n + 1, n + 2]);
    }
    let ground = mesh::SharedBody::new(fixed(Shape::Mesh { vertices, triangles })).unwrap();
    let b = Motion::still(Collider {
        shape: &ground.shape, tree: ground.tree(), hull: None, p: V::ZERO, q: Q::IDENTITY,
    });
    let point = Shape::Sphere { radius: 0. };
    let a = motion(&point, None, dvec3(-8., 2., -8.), Q::IDENTITY, dvec3(16., -4., 16.), V::ZERO);
    for first in [true, false] {
        let accept = |h: geometry::Cast| first || h.feature.triangle() != Some(0);
        TESTED.with(|n| n.set(0));
        let walk = geometry::cast(a, b, accept).unwrap();
        assert_eq!(TESTED.with(|n| n.get()), 2);
        let full = geometry::cast_full_scan(a, b, accept).unwrap();
        assert_eq!(format!("{walk:?}"), format!("{full:?}"));
        assert_eq!(walk.feature.triangle(), Some(if first { 0 } else { 1 }));
    }
}

#[test]
fn a_thin_triangle_keeps_its_face_tolerance_outside_its_box() {
    let ground = mesh::SharedBody::new(fixed(Shape::Mesh {
        vertices: vec![
            [0., 0., 0.], [0., 0., 1e-6], [1., 0., 0.],
            [-1., 0., 1.], [-1., 0., 2.], [0., 0., 1.],
        ],
        triangles: vec![[0, 1, 2], [3, 4, 5]],
    })).unwrap();
    let b = Motion::still(Collider {
        shape: &ground.shape, tree: ground.tree(), hull: None, p: V::ZERO, q: Q::IDENTITY,
    });
    let point = Shape::Sphere { radius: 0. };
    // The projected endpoint misses the short edge by 5e-5, but its edge
    // product is only -5e-11. The face test accepts this at fraction zero.
    let a = motion(&point, None, dvec3(-5e-5, 0., 0.), Q::IDENTITY, dvec3(1., 1., 0.), V::ZERO);
    let full = geometry::cast_full_scan(a, b, |_| true).unwrap();
    let walk = geometry::cast(a, b, |_| true).unwrap();
    assert_eq!(full.fraction, 0.);
    assert_eq!(format!("{walk:?}"), format!("{full:?}"));
}

#[test]
fn long_casts_test_only_triangles_near_their_path() {
    // 80,000 triangles in half-metre cells.
    let ground = mesh::SharedBody::new(fixed(field(200, 50., 0.05))).unwrap();
    let mesh = Collider {
        shape: &ground.shape,
        tree: ground.tree(),
        hull: None,
        p: dvec3(3., -1., 2.),
        q: Q::from_rotation_y(0.3),
    };
    let shapes = shapes();
    let hulls = shapes.iter().map(|s| convex::prepare(s).unwrap()).collect::<Vec<_>>();
    // Diagonals across the whole field that come down to it near the far
    // side, and one that stays above it all the way.
    for (k, from, to, spin) in [
        (0, dvec3(-45., 1., -40.), dvec3(50., -2.5, 48.), V::ZERO),
        (1, dvec3(48., 2., -44.), dvec3(-46., -3., 45.), V::ZERO),
        (2, dvec3(-40., 1.5, 45.), dvec3(44., -2., -46.), dvec3(0.2, 1., 0.)),
        (3, dvec3(-46., 3., -46.), dvec3(46., 3.2, 46.), V::ZERO),
    ] {
        let a = motion(&shapes[k], hulls[k].as_deref(), from, Q::IDENTITY, to - from, spin);
        let b = Motion::still(mesh);
        TESTED.with(|n| n.set(0));
        let walk = geometry::cast(a, b, |_| true);
        let tested = TESTED.with(|n| n.get());
        let full = geometry::cast_full_scan(a, b, |_| true);
        assert_eq!(format!("{walk:?}"), format!("{full:?}"), "shape {k}");
        assert_eq!(walk.is_some(), k != 3, "shape {k}");
        // The swept box of each of these holds most of the field.
        // The swept box holds most of the field, yet only the triangles
        // near the path, before the first hit, reach the narrow phase.
        let Shape::Mesh { vertices, triangles } = &ground.shape else { unreachable!() };
        let swept = a.bounds();
        let boxed = triangles
            .iter()
            .filter(|t| {
                let p = t.map(|i| mesh.p + mesh.q * vec(vertices[usize::from(i)]));
                let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
                lo.cmple(swept.max).all() && hi.cmpge(swept.min).all()
            })
            .count();
        assert!(k == 3 || boxed > 60_000, "shape {k}: {boxed}");
        assert!(tested < 1000, "shape {k}: {tested}");
    }
}

#[test]
fn bodies_rest_a_fast_ball_stops_and_a_walker_crosses_a_large_mesh() {
    let mut w = Physics::default();
    // 45,000 triangles over 60 m with a few centimetres of roughness.
    w.insert("ground", &fixed(field(150, 30., 0.04)), [0.; 3], IDENTITY).unwrap();
    let mut seed = 3u32;
    for (i, shape) in shapes().into_iter().skip(1).enumerate() {
        let p = [8. * random(&mut seed) as f32, 1.5, 8. * random(&mut seed) as f32];
        w.insert(&format!("b{i}"), &body(shape), p, IDENTITY).unwrap();
    }
    w.insert(
        "bullet",
        &Body {
            ccd: true,
            velocity: [3., -120., 2.],
            ..body(Shape::Sphere { radius: 0.05 })
        },
        [-5., 4., 5.],
        IDENTITY,
    )
    .unwrap();
    w.insert(
        "walker",
        &Body {
            kind: BodyKind::Kinematic,
            ccd: true,
            ..body(Shape::Capsule {
                radius: 0.3,
                half_height: 0.6,
            })
        },
        [-20., 1.05, -20.],
        IDENTITY,
    )
    .unwrap();
    let t = void();
    for tick in 0..300 {
        w.apply(
            "walker",
            BodyAction::MoveAndSlide(CharacterMove {
                displacement: [0.02, -0.05, 0.],
                ..Default::default()
            }),
        )
        .unwrap();
        w.step(&t, 0.).unwrap_or_else(|e| panic!("tick {tick}: {e}"));
    }
    for (id, p) in w.poses().filter(|(id, _)| *id != "ground") {
        // Nothing passes through the surface, which lies within 0.15 m of y = 0.
        assert!(p.translation[1] > -0.01, "{id}: {p:?}");
        if id != "walker" {
            assert_eq!(p.support.as_deref(), Some("ground"), "{id}: {p:?}");
        }
        // The ball keeps rolling on the speed it came in with.
        if id != "walker" && id != "bullet" {
            assert!(vec(p.velocity).length() < 0.2, "{id}: {p:?}");
        }
    }
    let walker = w.pose("walker").unwrap();
    assert!(walker.grounded && walker.translation[0] > -14.5, "{walker:?}");
    assert_eq!(walker.support.as_deref(), Some("ground"));
}

/// A touch says whether a query hits anything, and looks at fewer triangles to know it.
#[test]
fn a_touch_agrees_with_a_sweep_and_an_overlap() {
    let mut world = Physics::default();
    let still = [0., 0., 0., 1.];
    world.insert("field", &fixed(field(40, 6., 1.2)), [0.; 3], still).unwrap();
    let rock = Shape::Box { half_extents: [0.7, 0.9, 0.4] };
    for (k, layer) in [1, 2, 1].into_iter().enumerate() {
        let body = Body { kind: BodyKind::Static, shape: rock.clone(), layer, ..Default::default() };
        world.insert(&format!("rock{k}"), &body, [k as f32 * 3. - 3., 2., 1.], still).unwrap();
    }
    let gate = Body { kind: BodyKind::Static, sensor: true, shape: rock, ..Default::default() };
    world.insert("gate", &gate, [4., 3., -3.], still).unwrap();
    let index = world.query_index_where(|_, _, _| true);
    let ground = crate::Terrain::default();
    let mut seed = 5u32;
    let (mut hits, mut misses, mut looked, mut all) = (0, 0, 0, 0);
    for case in 0..600 {
        let radius = [0.2f32, 0.6, 2.][case % 3];
        let shape = if case % 2 == 0 { Shape::Sphere { radius } } else { Shape::Capsule { radius, half_height: 0.8 } };
        let mut near = |size: f64| (random(&mut seed) * size) as f32;
        let at = [near(6.), 2.2 + near(2.), near(6.)];
        let way = if case % 5 == 0 { [0.; 3] } else { [near(3.), near(0.8), near(3.)] };
        let filter = QueryFilter {
            terrain: false,
            limit: 1,
            mask: if case % 7 == 0 { 2 } else { u32::MAX },
            ignore: (case % 4 == 0).then(|| "rock0".into()),
            ..Default::default()
        };
        let (translation, rotation) = (at, still);
        let query = if way == [0.; 3] {
            PhysicsQuery::Overlap { shape: shape.clone(), translation, rotation, filter: filter.clone() }
        } else {
            PhysicsQuery::Sweep { shape: shape.clone(), translation, rotation, displacement: way, filter: filter.clone() }
        };
        TESTED.with(|n| n.set(0));
        let touch = index.touches(&shape, at, way, &filter).unwrap();
        looked += TESTED.with(|n| n.replace(0));
        let hit = !index.query(&ground, &query).unwrap().is_empty();
        all += TESTED.with(|n| n.get());
        assert_eq!(touch, hit, "case {case}: {query:?}");
        if hit { hits += 1 } else { misses += 1 }
    }
    assert!(hits > 150 && misses > 150, "{hits} {misses}");
    assert!(looked * 3 < all * 2, "{looked} of {all} triangles");
}
