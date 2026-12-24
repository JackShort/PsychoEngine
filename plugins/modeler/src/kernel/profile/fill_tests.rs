//! Filling large outlines must be quick and give what the plain way gives.
use super::{Area, Ring, check::{Cell, cell, side}, fill::{clip, triangulate}};
use glam::DVec2;
use std::time::Instant;

/// Ear clipping as in the books: every corner against every other.
fn plainly(cells: &[Cell], mut ring: Vec<u32>) -> Option<Vec<[u32; 3]>> {
    let c = |i: u32| cells[i as usize];
    let mut out = vec![];
    let mut at = 0;
    while ring.len() > 3 {
        let n = ring.len();
        let turn = |i: usize| [ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]].map(c);
        let ear = |i: usize| {
            let [p, q, r] = turn(i);
            side(p, q, r) > 0
                && (0..n).all(|k| {
                    let ([a, x, b], inside) = (turn(k), |x| side(p, q, x) >= 0 && side(q, r, x) >= 0 && side(r, p, x) >= 0);
                    side(a, x, b) > 0 || x == p || x == q || x == r || !inside(x)
                })
        };
        let i = (0..n).map(|k| (at + k) % n).find(|&i| ear(i))?;
        out.push([ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]]);
        ring.remove(i);
        at = i + 1;
    }
    let [a, b, d] = [0, 1, 2].map(|i| c(ring[i]));
    (side(a, b, d) > 0).then(|| out.push([ring[0], ring[1], ring[2]]))?;
    Some(out)
}
fn round(center: DVec2, radius: impl Fn(usize) -> f64, n: usize) -> Ring {
    let at = |i: usize| center + DVec2::from_angle(i as f64 / n as f64 * std::f64::consts::TAU) * radius(i);
    Ring::new((0..n).map(at).collect())
}

#[test]
fn clipping_with_a_grid_gives_what_clipping_without_one_gives() {
    let mut x = 77u64;
    let mut roll = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 12) as f64 / (1u64 << 52) as f64
    };
    for n in [4, 5, 9, 30, 120, 300] {
        for _ in 0..8 {
            let radii: Vec<f64> = (0..n).map(|_| 0.1 + roll()).collect();
            let stretch = [1., 0.01, 40.][(roll() * 3.) as usize];
            // Snapped, so that many corners line up.
            let snap = |p: DVec2| ((p * 20.).round() / 20.) * DVec2::new(1., stretch);
            for points in [round(DVec2::ZERO, |i| radii[i], n).points, round(DVec2::ZERO, |i| radii[i], n).points.into_iter().map(snap).collect()] {
                let cells: Vec<Cell> = points.iter().map(|&p| cell(p)).collect();
                let ring: Vec<u32> = (0..n as u32).collect();
                assert_eq!(clip(&cells, ring.clone()).ok(), plainly(&cells, ring), "{points:?}");
            }
        }
    }
}

fn filled(area: &Area) {
    let start = Instant::now();
    let list = triangulate(area).unwrap();
    let time = start.elapsed();
    let points: Vec<DVec2> = area.rings().flat_map(|r| r.points.iter().copied()).collect();
    assert_eq!(list.len(), points.len() + 2 * area.holes.len() - 2);
    let sum: f64 = list.iter().map(|t| t.map(|i| points[i as usize])).map(|[a, b, c]| (b - a).perp_dot(c - a) * 0.5).sum();
    let whole: f64 = area.rings().map(Ring::area).sum();
    assert!((sum - whole).abs() < 1e-9 * whole.abs().max(1.), "{sum} and {whole}");
    println!("{} points in {time:?}", points.len());
    assert!(time.as_secs_f64() < 8., "{} points took {time:?}", points.len());
}
#[test]
fn outlines_at_the_limit_fill_quickly() {
    let plate = Ring::new([[-1., -1.], [50., -1.], [50., 50.], [-1., 50.]].map(DVec2::from_array).to_vec());
    let holes = (0..2401).map(|i| {
        let mut hole = round(DVec2::new((i % 49) as f64, (i / 49) as f64), |_| 0.3, 8);
        hole.reverse();
        hole
    });
    filled(&Area { outer: plate, holes: holes.collect() });
    // A band wound up thirty times.
    let turn = |i: usize, out: f64| DVec2::from_angle(i as f64 * 0.021) * (1. + i as f64 * 0.01 + out);
    let spiral = (0..9000).map(|i| turn(i, 1.5)).chain((0..9000).rev().map(|i| turn(i, 0.)));
    filled(&Area { outer: Ring::new(spiral.collect()), holes: vec![] });
}
