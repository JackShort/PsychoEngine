//! The evidence behind two choices: how a blend turns its field into
//! triangles, and which subdivision scheme rounds a box. Run with
//! `cargo test -p pe-modeler compare -- --nocapture` for the numbers.
use super::{
    contour::{Contour, Crossing},
    field::{Field, Scratch, Source},
    grid::Grid,
    remesh::quality,
    subdivide,
    tests::{ball, block, rod},
};
use crate::kernel::{doc::Axis, solid::Solid};
use glam::DVec3;
use std::collections::HashMap;

struct Score {
    name: &'static str,
    triangles: usize,
    /// Mean and least of the smallest angle of each triangle, in degrees.
    angles: (f64, f64),
    /// Share of triangles with an angle under 15 degrees.
    slivers: f64,
    /// Distance from the surface to the middle of a triangle, in cells.
    mean: f64,
    most: f64,
    /// Mean angle between a triangle and the surface under it, in degrees.
    tilt: f64,
}

/// The three meshes share one field, one grid and the same crossings, so only
/// the method differs.
fn score(items: &[Solid], radius: f64, cell: f64) -> [Score; 3] {
    let bounds = items.iter().filter_map(|s| s.bounds()).reduce(|a, b| a.union(b)).unwrap();
    let field = Field { sources: items.iter().map(Source::new).collect(), solid: items.len(), radius };
    let grid = Grid::new(&field, bounds, cell);
    let contour = Contour::new(&field, &grid);
    let rings = contour.rings();
    let middles: Vec<DVec3> = rings.iter().map(|(_, r)| r.iter().map(|c| c.point).sum::<DVec3>() / r.len() as f64).collect();
    let nets = contour.quads().into_iter().flat_map(|(q, _)| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    // Marching cubes puts its corners on the crossings and spans each loop.
    let (mut points, mut cubes) = (vec![], vec![]);
    for (_, ring) in &rings {
        let first = points.len() as u32;
        points.extend(around(ring));
        cubes.extend((1..ring.len() as u32 - 1).map(|k| [first, first + k, first + k + 1]));
    }
    let dual = contour.mesh();
    let judge = |name, points: &[DVec3], triangles: &Vec<[u32; 3]>| {
        let everything = field.everything();
        let mut scratch = Scratch::default();
        let (mut mean, mut most, mut tilt, mut slivers) = (0., 0f64, 0., 0.);
        for t in triangles {
            let [a, b, c] = t.map(|i| points[i as usize]);
            let v = field.at((a + b + c) / 3., &everything, &mut scratch);
            mean += v.distance.abs() / cell;
            most = most.max(v.distance.abs() / cell);
            tilt += (b - a).cross(c - a).normalize_or(v.normal).dot(v.normal).abs().min(1.).acos().to_degrees();
            slivers += f64::from(quality(&[a, b, c], &[[0, 1, 2]]).1 < 15.);
        }
        let n = triangles.len() as f64;
        Score { name, triangles: triangles.len(), angles: quality(points, triangles), slivers: slivers / n, mean: mean / n, most, tilt: tilt / n }
    };
    [judge("marching cubes", &points, &cubes), judge("surface nets", &middles, &nets), judge("dual contouring", &dual.0, &dual.1)]
}

/// The crossings of one loop in order around it.
fn around(ring: &[Crossing]) -> Vec<DVec3> {
    let middle = ring.iter().map(|c| c.point).sum::<DVec3>() / ring.len() as f64;
    let up = ring.iter().map(|c| c.value.normal).sum::<DVec3>().normalize_or(DVec3::Y);
    let (x, y) = up.any_orthonormal_pair();
    let mut out: Vec<DVec3> = ring.iter().map(|c| c.point).collect();
    out.sort_by(|a, b| {
        let turn = |p: &DVec3| (*p - middle).dot(y).atan2((*p - middle).dot(x));
        turn(a).total_cmp(&turn(b))
    });
    out
}

#[test]
fn compare_ways_to_mesh_a_blend() {
    let smooth = [ball(0.1, [0.; 3]), rod(0.04, 0.4, Axis::X, [0.15, 0., 0.])];
    let sharp = [block([0.2, 0.14, 0.17], [0.003, 0.004, 0.001])];
    for (what, items, radius) in [("ball and rod", &smooth[..], 0.04), ("box", &sharp[..], 0.)] {
        let all = score(items, radius, 0.01);
        println!("{what}\n  method           triangles  mean angle  least  slivers  mean off  most off  tilt");
        for s in &all {
            println!(
                "  {:<16} {:9} {:11.1} {:6.1} {:7.1}% {:9.4} {:9.4} {:5.2}",
                s.name, s.triangles, s.angles.0, s.angles.1, s.slivers * 100., s.mean, s.most, s.tilt
            );
        }
        let [cubes, nets, dual] = &all;
        assert!(dual.slivers < 0.1 * cubes.slivers.max(0.01), "{what}");
        assert!(dual.mean <= nets.mean + 1e-9 && dual.most <= nets.most + 1e-9, "{what}");
        if radius == 0. {
            // Only dual contouring reaches the corners of a box.
            assert!(dual.most < 0.01 && nets.most > 0.2 && cubes.most > 0.1, "{what}");
        }
    }
}

/// Loop, "Smooth Subdivision Surfaces Based on Triangles" (1987).
fn by_triangles(points: &[DVec3], triangles: &[[u32; 3]]) -> (Vec<DVec3>, Vec<[u32; 3]>) {
    let mut sides: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut rings: Vec<Vec<u32>> = vec![vec![]; points.len()];
    for t in triangles {
        for k in 0..3 {
            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            sides.entry(subdivide::key(a, b)).or_default().push(c);
            rings[a as usize].push(b);
        }
    }
    let p = |i: u32| points[i as usize];
    let mut out: Vec<DVec3> = rings
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let n = r.len() as f64;
            let b = (0.625 - (0.375 + 0.25 * (std::f64::consts::TAU / n).cos()).powi(2)) / n;
            points[i] * (1. - n * b) + r.iter().map(|&j| p(j)).sum::<DVec3>() * b
        })
        .collect();
    let mut keys: Vec<_> = sides.keys().copied().collect();
    keys.sort_unstable();
    let mut middle = HashMap::new();
    for k in keys {
        middle.insert(k, out.len() as u32);
        out.push((p(k.0) + p(k.1)) * 0.375 + sides[&k].iter().map(|&c| p(c)).sum::<DVec3>() * 0.125);
    }
    let made = triangles.iter().flat_map(|t| {
        let m: [u32; 3] = std::array::from_fn(|k| middle[&subdivide::key(t[k], t[(k + 1) % 3])]);
        [[t[0], m[0], m[2]], [m[0], t[1], m[1]], [m[2], m[1], t[2]], m]
    });
    (out, made.collect())
}

/// How far a shape is from its own mirror image across a plane that the box is
/// symmetric about.
fn lopsided(points: &[DVec3]) -> f64 {
    let far = |f: DVec3| points.iter().map(|&p| points.iter().map(|q| (p * f).distance(*q)).fold(f64::INFINITY, f64::min)).fold(0., f64::max);
    far(DVec3::new(-1., 1., 1.)).max(far(DVec3::new(1., -1., 1.))).max(far(DVec3::new(1., 1., -1.)))
}

#[test]
fn compare_ways_to_subdivide_a_box() {
    let cube = block([1.; 3], [0.; 3]);
    let mut loops = (cube.points.clone(), cube.triangles.clone());
    for _ in 0..3 {
        loops = by_triangles(&loops.0, &loops.1);
    }
    let quads = subdivide(&cube, 3, None, None).unwrap();
    let (by_loop, by_quads) = (lopsided(&loops.0), lopsided(&quads.points));
    println!("a unit cube after three levels, distance from its mirror image: Loop {by_loop:.4}, Catmull-Clark {by_quads:.1e}");
    assert!(by_quads < 1e-12 && by_loop > 0.01);
}
