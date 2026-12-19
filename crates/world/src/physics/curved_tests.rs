use super::geometry::{self, Collider, Motion};
use super::*;
use crate::{Landform, Terrain};

fn void() -> Terrain {
    Terrain {
        form: Landform::Void,
        ..Default::default()
    }
}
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
fn at(shape: &Shape, p: V, q: Q) -> Collider<'_> {
    Collider {
        shape,
        tree: None,
        hull: None,
        p,
        q,
    }
}
fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} != {b} (tolerance {tolerance})");
}
fn random(seed: &mut u32) -> f64 {
    *seed = crate::mix(*seed);
    f64::from(*seed) / f64::from(u32::MAX) * 2. - 1.
}

/// Greatest extent along d, written independently of the solver.
fn reach(c: Collider, d: V) -> f64 {
    let local = c.q.conjugate() * d;
    c.p.dot(d)
        + match *c.shape {
            Shape::Sphere { radius } => f64::from(radius) * d.length(),
            Shape::Box { half_extents } => vec(half_extents).dot(local.abs()),
            Shape::Capsule {
                radius,
                half_height,
            } => f64::from(half_height) * local.y.abs() + f64::from(radius) * d.length(),
            Shape::Cylinder {
                radius,
                half_height,
                ..
            } => {
                f64::from(half_height) * local.y.abs()
                    + f64::from(radius) * local.x.hypot(local.z)
            }
            Shape::Cone {
                radius,
                half_height,
                ..
            } => {
                let h = f64::from(half_height);
                (h * local.y).max(-h * local.y + f64::from(radius) * local.x.hypot(local.z))
            }
            _ => unreachable!(),
        }
}
fn separation_along(a: Collider, b: Collider, n: V) -> f64 {
    -reach(a, -n) - reach(b, n)
}

#[test]
fn separation_is_the_greatest_over_all_directions() {
    let shapes = [
        cylinder(0.4, 0.7),
        cone(0.5, 0.6),
        Shape::Sphere { radius: 0.3 },
        cube(0.5, 0.2, 0.35),
        Shape::Capsule {
            radius: 0.2,
            half_height: 0.5,
        },
        cylinder(0.9, 0.05),
        cone(0.1, 0.9),
    ];
    let curved = [0, 1, 5, 6];
    let mut seed = 77u32;
    let mut worst = 0f64;
    for case in 0..900 {
        let i = curved[case % 4];
        let j = (case / 4) % shapes.len();
        let spin = |seed: &mut u32| {
            Q::from_scaled_axis(dvec3(random(seed), random(seed), random(seed)) * 2.5)
        };
        // From clearly apart, through touching, to centre inside centre.
        let distance = [2.5, 1.4, 1.0, 0.8, 0.5, 0.2, 0.02][case % 7];
        let offset = dvec3(random(&mut seed), random(&mut seed), random(&mut seed))
            .normalize()
            * distance;
        let a = at(&shapes[i], offset + V::splat(40.), spin(&mut seed));
        let b = at(&shapes[j], V::splat(40.), spin(&mut seed));
        let c = geometry::gap(a, b);
        let back = geometry::gap(b, a);
        near(c.n.length(), 1., 1e-12);
        // The gap is exact along its normal.
        near(c.gap, separation_along(a, b, c.n), 1e-9);
        // Apart, touching and in the overlaps a solver works with, the
        // normal is the one direction of greatest separation. Once most of
        // one shape is inside the other there are several directions of
        // locally least penetration, and one of them is reported.
        let shallow = c.gap > -0.1;
        if shallow {
            assert!(
                (c.gap - back.gap).abs() < 1e-7 + 2e-5 * c.gap * c.gap,
                "case {case} {i}/{j} d={distance}: gap {} back {} (n {:?} / {:?})",
                c.gap,
                back.gap,
                c.n,
                back.n
            );
        }
        let mut best = c.gap;
        let mut axis = c.n;
        if shallow {
            for k in 0..3000 {
                let y = 1. - (2. * f64::from(k) + 1.) / 3000.;
                let r = (1. - y * y).sqrt();
                let turn = glam::DVec2::from_angle(f64::from(k) * 2.399963229728653);
                let d = dvec3(r * turn.x, y, r * turn.y);
                let s = separation_along(a, b, d);
                if s > best {
                    best = s;
                    axis = d;
                }
            }
        }
        // No direction, or no nearby direction, separates the pair by more.
        let mut step = if shallow { 0.03 } else { 0.002 };
        for _ in 0..60 {
            let mut improved = false;
            for d in [V::X, -V::X, V::Y, -V::Y, V::Z, -V::Z] {
                let trial = (axis + d * step).normalize();
                let s = separation_along(a, b, trial);
                if s > best {
                    best = s;
                    axis = trial;
                    improved = true;
                }
            }
            if !improved {
                step *= 0.5;
            }
        }
        let slack = 2e-7 + 2e-5 * c.gap.min(0.) * c.gap.min(0.);
        if shallow {
            worst = worst.max(best - c.gap);
        }
        assert!(
            best <= c.gap + slack,
            "case {case}: shapes {i}/{j} at {distance}: sampled {best} beats {}",
            c.gap
        );
        if c.gap < -1e-6 {
            // A penetrating pair separates when moved out along the normal.
            let moved = at(a.shape, a.p + c.n * (1e-6 - c.gap), a.q);
            assert!(geometry::gap(moved, b).gap > 0., "case {case}");
        }
    }
    assert!(worst < 2e-7, "{worst}");
}

#[test]
fn flat_features_give_exact_normals_and_spanning_contacts() {
    let floor = cube(2., 0.5, 2.);
    let ground = at(&floor, dvec3(0., -0.5, 0.), Q::IDENTITY);
    let can = cylinder(0.5, 1.);
    // Standing on a cap. The rim spans the support and the normal is exact.
    let upright = geometry::contacts(at(&can, dvec3(0.3, 1.0001, -0.2), Q::IDENTITY), ground, 0.00025);
    assert_eq!(upright.contacts().len(), 4);
    for c in upright.contacts() {
        assert_eq!(c.n, V::Y);
        near(c.gap, 0.0001, 1e-12);
        near(c.p.y, 0.00005, 1e-12);
        near((c.p - dvec3(0.3, c.p.y, -0.2)).length(), 0.5, 1e-9);
    }
    // Lying on its side. Both ends of the line of contact are reported.
    let side = Q::from_rotation_z(std::f64::consts::FRAC_PI_2);
    let lying = geometry::contacts(at(&can, dvec3(0., 0.4999, 0.), side), ground, 0.00025);
    assert_eq!(lying.contacts().len(), 2);
    let mut ends = lying.contacts().iter().map(|c| c.p.x).collect::<Vec<_>>();
    ends.sort_by(f64::total_cmp);
    near(ends[0], -1., 1e-9);
    near(ends[1], 1., 1e-9);
    for c in lying.contacts() {
        assert_eq!(c.n, V::Y);
        near(c.gap, -0.0001, 1e-9);
    }
    // A cap overhanging an edge keeps only the part over the face.
    let over = geometry::contacts(at(&can, dvec3(2.2, 1., 0.), Q::IDENTITY), ground, 0.00025);
    assert!(over.contacts().len() >= 3);
    assert!(over.contacts().iter().all(|c| c.p.x <= 2. + 1e-9 && c.n == V::Y));
    assert!(over.contacts().iter().any(|c| c.p.x > 1.99));
    // A slightly tilted cap rests on its lowest rim point.
    let tilt = Q::from_rotation_z(0.01);
    let tilted = geometry::contacts(at(&can, dvec3(0., 1.0049, 0.), tilt), ground, 0.00025);
    assert_eq!(tilted.contacts().len(), 1);
    assert!(tilted.contacts()[0].p.x < -0.48);
    // A cone stands on its base, balances on its apex and lies on a slant line.
    let spike = cone(0.5, 0.5);
    let standing = geometry::contacts(at(&spike, dvec3(0., 0.5, 0.), Q::IDENTITY), ground, 0.00025);
    assert_eq!(standing.contacts().len(), 4);
    let flip = Q::from_rotation_x(std::f64::consts::PI);
    let apex = geometry::contacts(at(&spike, dvec3(0.1, 0.5, 0.1), flip), ground, 0.00025);
    assert_eq!(apex.contacts().len(), 1);
    near(apex.contacts()[0].p.x, 0.1, 1e-9);
    near(apex.contacts()[0].n.y, 1., 1e-12);
    // A slant at 45 degrees to the axis. Roll it onto the floor.
    let wide = cone(1., 0.5);
    let roll = Q::from_rotation_z(-3. * std::f64::consts::FRAC_PI_4);
    let base = roll * dvec3(1., -0.5, 0.);
    let slant = geometry::contacts(at(&wide, dvec3(0., -base.y, 0.), roll), ground, 0.00025);
    assert_eq!(slant.contacts().len(), 2, "{:?}", slant.contacts());
    for c in slant.contacts() {
        near(c.n.y, 1., 1e-9);
        near(c.gap, 0., 1e-9);
    }
}

#[test]
fn curved_pairs_match_closed_forms() {
    let can = cylinder(0.5, 1.);
    let ball = Shape::Sphere { radius: 0.25 };
    let origin = at(&can, V::ZERO, Q::IDENTITY);
    // Beside the wall, above a cap and off the rim.
    let c = geometry::gap(at(&ball, dvec3(1., 0.3, 0.), Q::IDENTITY), origin);
    near(c.gap, 0.25, 1e-12);
    near(c.n.x, 1., 1e-12);
    let c = geometry::gap(at(&ball, dvec3(0.2, 1.5, 0.1), Q::IDENTITY), origin);
    near(c.gap, 0.25, 1e-12);
    assert_eq!(c.n, V::Y);
    let c = geometry::gap(at(&ball, dvec3(0.8, 1.4, 0.), Q::IDENTITY), origin);
    near(c.gap, 0.5 - 0.25, 1e-12);
    near(c.n.x, 0.6, 1e-9);
    near(c.n.y, 0.8, 1e-9);
    // Deep inside, the nearest wall is the way out.
    let c = geometry::gap(at(&ball, dvec3(0.3, 0., 0.), Q::IDENTITY), origin);
    near(c.gap, -0.2 - 0.25, 1e-9);
    near(c.n.x, 1., 1e-9);
    // Crossed and parallel cylinders.
    let cross = Q::from_rotation_x(std::f64::consts::FRAC_PI_2);
    let c = geometry::gap(at(&can, dvec3(1.2, 0., 0.), cross), origin);
    near(c.gap, 0.2, 1e-10);
    near(c.n.x, 1., 1e-9);
    let pair = geometry::contacts(at(&can, dvec3(1.0001, 0.5, 0.), Q::IDENTITY), origin, 0.00025);
    assert_eq!(pair.contacts().len(), 2);
    let mut ends = pair.contacts().iter().map(|c| c.p.y).collect::<Vec<_>>();
    ends.sort_by(f64::total_cmp);
    near(ends[0], -0.5, 1e-9);
    near(ends[1], 1., 1e-9);
    // Stacked caps overlap in a lens. Every witness lies in both discs.
    let stack = geometry::contacts(at(&can, dvec3(0.6, 2., 0.), Q::IDENTITY), origin, 0.00025);
    assert!(stack.contacts().len() >= 3, "{:?}", stack.contacts());
    for c in stack.contacts() {
        assert_eq!(c.n, V::Y);
        near(c.p.y, 1., 1e-9);
        assert!(c.p.x.hypot(c.p.z) <= 0.5 + 1e-9);
        assert!((c.p.x - 0.6).hypot(c.p.z) <= 0.5 + 1e-9);
    }
    // A cone tip against a wall and a slant against a ball.
    let spike = cone(0.5, 0.5);
    let wall = cube(0.5, 2., 2.);
    let lean = Q::from_rotation_z(-std::f64::consts::FRAC_PI_2);
    let c = geometry::gap(
        at(&spike, V::ZERO, lean),
        at(&wall, dvec3(1.2, 0., 0.), Q::IDENTITY),
    );
    near(c.gap, 0.2, 1e-10);
    near(c.n.x, -1., 1e-9);
    let wide = cone(1., 0.5);
    let out = dvec3(1., 1., 0.).normalize();
    let c = geometry::gap(at(&ball, out, Q::IDENTITY), at(&wide, V::ZERO, Q::IDENTITY));
    near(c.gap, 1. - 0.125f64.sqrt() - 0.25, 1e-10);
    near(c.n.dot(out), 1., 1e-12);
}

#[test]
fn rays_use_the_exact_surface() {
    let mut w = Physics::default();
    w.insert("can", &fixed(cylinder(0.5, 1.)), [0., 2., 0.], IDENTITY).unwrap();
    w.insert("cone", &fixed(cone(1., 1.)), [5., 2., 0.], IDENTITY).unwrap();
    let ray = |origin: [f32; 3], direction: [f32; 3]| {
        w.query(
            &void(),
            &PhysicsQuery::Ray {
                origin,
                direction,
                distance: 20.,
                filter: QueryFilter::default(),
            },
        )
        .unwrap()
    };
    let top = ray([0.2, 9., 0.1], [0., -1., 0.]);
    near(top[0].distance.into(), 6., 1e-6);
    assert_eq!(top[0].normal, [0., 1., 0.]);
    let wall = ray([-4., 2.5, 0.3], [1., 0., 0.]);
    near(wall[0].distance.into(), 4. - 0.4, 1e-6);
    near(wall[0].normal[0].into(), -0.8, 1e-6);
    near(wall[0].normal[2].into(), 0.6, 1e-6);
    assert!(ray([-4., 2.5, 0.51], [1., 0., 0.]).iter().all(|h| h.id != "can"));
    assert!(ray([-4., 3.01, 0.], [1., 0., 0.]).is_empty());
    // Halfway up the cone its radius is one half and its normal leans upward.
    let slope = ray([5., 2., 9.], [0., 0., -1.]);
    assert_eq!(slope[0].id, "cone");
    near(slope[0].distance.into(), 8.5, 1e-6);
    near(
        f64::from(slope[0].normal[1]),
        (1f64 / 5.).sqrt(),
        1e-6,
    );
    let apex = ray([5., 9., 0.], [0., -1., 0.]);
    near(apex[0].distance.into(), 6., 1e-6);
    let base = ray([5.3, -5., 0.2], [0., 1., 0.]);
    near(base[0].distance.into(), 6., 1e-6);
    assert_eq!(base[0].normal, [0., -1., 0.]);
    // Steeper than the slant, through the mirror image above the apex,
    // and past the apex on the far side.
    let steep = ray([5.2, 9., 0.], [-0.01, -1., 0.]);
    near(steep[0].point[1].into(), 1.39 / 0.51, 1e-5);
    let mirror = ray([5.05, 4., 0.], [0., -1., 0.]);
    near(mirror[0].point[1].into(), 2.9, 1e-6);
    near(mirror[0].normal[0].into(), (0.8f64).sqrt(), 1e-6);
    assert!(ray([4., 3.2, 0.], [1., 0., 0.]).is_empty());
    let inside = ray([0.1, 2., 0.], [1., 0., 0.]);
    assert_eq!(inside[0].distance, 0.);
    assert!(inside[0].penetration > 0.39);
}

#[test]
fn sweeps_agree_both_ways_and_cover_sampled_overlaps() {
    let shapes = [
        cylinder(0.3, 0.5),
        cone(0.4, 0.45),
        Shape::Sphere { radius: 0.35 },
        cube(0.5, 0.2, 0.33),
        Shape::Capsule {
            radius: 0.22,
            half_height: 0.5,
        },
    ];
    let mut seed = 4127u32;
    for i in 0..600 {
        let spin = |seed: &mut u32| {
            Q::from_scaled_axis(dvec3(random(seed), random(seed), random(seed)) * 2.)
        };
        let start = at(
            &shapes[i % 2],
            dvec3(-3., random(&mut seed), random(&mut seed)),
            spin(&mut seed),
        );
        let end = at(&shapes[(i / 2) % 5], V::ZERO, spin(&mut seed));
        let mut a = Motion {
            collider: start,
            travel: dvec3(6., 0., 0.),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let mut b = Motion::still(end);
        if i >= 200 {
            a.spin = dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 1.5;
            b.spin = dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 1.5;
            b.travel = dvec3(random(&mut seed), random(&mut seed), random(&mut seed)) * 0.6;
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
            // Nothing overlaps before the reported time of impact.
            for j in 0..12 {
                let t = hit.fraction * f64::from(j) / 12.;
                assert!(geometry::gap(a.at(t), b.at(t)).gap > -1e-6, "case {i} at {t}");
            }
        }
        for j in 0..=48 {
            let t = j as f64 / 48.;
            if geometry::gap(a.at(t), b.at(t)).gap <= 0. {
                assert!(
                    cast.is_some_and(|h| h.fraction <= t + 1e-6),
                    "case {i}: {start:?} -> {end:?}"
                );
                break;
            }
        }
    }
}
