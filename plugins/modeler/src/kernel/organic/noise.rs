//! Seeded noise from integer hashes and plain arithmetic, so it gives the same
//! bits on every machine. Gradient noise after Perlin, "Improving Noise"
//! (2002), and cells after Worley, "A Cellular Texture Basis Function" (1996).
use glam::{DVec3, I64Vec3};

/// How fast averaging takes height away. Measured in the test below.
const FLATTENS: f64 = 1.9;

fn hash(p: I64Vec3, seed: u64) -> u64 {
    let mut h = seed ^ 0x9e37_79b9_7f4a_7c15;
    for x in p.to_array() {
        h = (h ^ x as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 31;
    }
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ h >> 29
}
/// Three numbers from 0 to 1.
fn three(h: u64) -> DVec3 {
    let f = |shift: u32| ((h >> shift) & 0x1f_ffff) as f64 / 2_097_152.;
    DVec3::new(f(0), f(21), f(42))
}

/// Smooth hills and hollows about one unit apart, from -1 to 1.
pub fn hills(p: DVec3, seed: u64) -> f64 {
    let low = p.floor();
    let f = p - low;
    let fade = f * f * f * (f * (f * 6. - 15.) + 10.);
    let at = low.as_i64vec3();
    let corner = |k: i64| {
        let step = I64Vec3::new(k & 1, k >> 1 & 1, k >> 2);
        // Towards the edges of a cube, which spreads directions evenly.
        const WAYS: [[f64; 3]; 12] = [
            [1., 1., 0.], [-1., 1., 0.], [1., -1., 0.], [-1., -1., 0.], [1., 0., 1.], [-1., 0., 1.],
            [1., 0., -1.], [-1., 0., -1.], [0., 1., 1.], [0., -1., 1.], [0., 1., -1.], [0., -1., -1.],
        ];
        DVec3::from_array(WAYS[(hash(at + step, seed) % 12) as usize]).dot(f - step.as_dvec3())
    };
    let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let x = |k: i64| mix(corner(k), corner(k + 1), fade.x);
    let y = |k: i64| mix(x(k), x(k + 2), fade.y);
    mix(y(0), y(4), fade.z).clamp(-1., 1.)
}

/// Hills drawn out along `run` to about `along` times their length. Averaging
/// noise along a direction turns it into streaks that follow the direction
/// even where it changes: Cabral and Leedom, "Imaging Vector Fields Using Line
/// Integral Convolution" (1993). A shorter `run` draws them out less.
pub fn streaks(p: DVec3, run: DVec3, along: f64, seed: u64) -> f64 {
    // Two samples to a hill.
    let n = along.ceil() as i32;
    let step = run * ((along - 1.) / f64::from(n));
    let (mut sum, mut total) = (0., 0.);
    for k in -n..=n {
        let w = 1. - f64::from(k.abs()) / f64::from(n + 1);
        sum += hills(p + step * f64::from(k), seed) * w;
        total += w;
    }
    // Averaging flattens. This brings the height back.
    let gain = (1. + FLATTENS * (along - 1.) * run.length()).sqrt();
    (sum / total * gain).clamp(-1., 1.)
}

/// Distance to the border between the two nearest of scattered seeds, 0 on
/// the border and near 1 in the middle of a cell. Cells are `along` times as
/// long as wide in the direction of `run`, less where it is shorter.
pub fn plates(p: DVec3, run: DVec3, along: f64, seed: u64) -> f64 {
    if along > 1. {
        return long_plates(p, run, along, seed);
    }
    let at = p.floor().as_i64vec3();
    let mut near = [(f64::INFINITY, DVec3::ZERO); 2];
    for k in 0..27 {
        let cell = at + I64Vec3::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1);
        let q = cell.as_dvec3() + three(hash(cell, seed)) * 0.8 + 0.1;
        let d = p.distance_squared(q);
        if d < near[0].0 {
            near = [(d, q), near[0]];
        } else if d < near[1].0 {
            near[1] = (d, q);
        }
    }
    let apart = near[0].1.distance(near[1].1).max(1e-9);
    ((near[1].0 - near[0].0) / apart).clamp(0., 1.)
}

fn long_plates(p: DVec3, run: DVec3, along: f64, seed: u64) -> f64 {
    let clear = run.length().min(1.);
    let way = run.normalize_or_zero();
    // Lengths along the run count for less.
    let less = 1. - (1. / (1. + (along - 1.) * clear)).powi(2);
    let far = |q: DVec3| {
        let (d, t) = (p - q, (p - q).dot(way));
        d.length_squared() - t * t * less
    };
    let mut near = [(f64::INFINITY, DVec3::ZERO); 2];
    let reach = (2. * (1. + (along - 1.) * clear)).ceil() as i32;
    let mut last = I64Vec3::MAX;
    for k in -reach..=reach {
        let at = (p + way * f64::from(k)).floor().as_i64vec3();
        if at == last {
            continue;
        }
        last = at;
        for i in 0..125 {
            let cell = at + I64Vec3::new(i % 5 - 2, i / 5 % 5 - 2, i / 25 - 2);
            let h = hash(cell, seed);
            // Longer cells need fewer seeds.
            if (h >> 40) as f64 * along >= (1u64 << 24) as f64 {
                continue;
            }
            let q = cell.as_dvec3() + three(hash(cell, !seed)) * 0.8 + 0.1;
            let d = far(q);
            if q == near[0].1 || q == near[1].1 {
                continue;
            }
            if d < near[0].0 {
                near = [(d, q), near[0]];
            } else if d < near[1].0 {
                near[1] = (d, q);
            }
        }
    }
    if near[1].0 == f64::INFINITY {
        return 1.;
    }
    let between = near[0].1 - near[1].1;
    let apart = (between.length_squared() - between.dot(way).powi(2) * less).max(1e-18).sqrt();
    ((near[1].0 - near[0].0) / apart).clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn noise_is_even_smooth_and_seeded() {
        let at = |i: i32| DVec3::new(f64::from(i) * 0.37, f64::from(i) * 0.11 - 40., f64::from(i % 97) * 0.23);
        let all: Vec<f64> = (0..20_000).map(|i| hills(at(i), 7)).collect();
        let mean = all.iter().sum::<f64>() / all.len() as f64;
        let most = all.iter().fold(0f64, |m, x| m.max(x.abs()));
        assert!(mean.abs() < 0.02 && (0.6..=1.).contains(&most), "{mean} {most}");
        for i in 0..200 {
            let p = at(i);
            assert!((hills(p + DVec3::splat(1e-4), 7) - hills(p, 7)).abs() < 1e-3);
            let cells = |p, long| plates(p, DVec3::X, long, 7);
            assert!((cells(p + DVec3::splat(1e-4), 1.) - cells(p, 1.)).abs() < 1e-3);
            assert!((cells(p + DVec3::splat(1e-4), 4.) - cells(p, 4.)).abs() < 1e-3);
        }
        assert!((0..50).any(|i| (hills(at(i), 7) - hills(at(i), 8)).abs() > 0.1));
    }
    #[test]
    fn streaks_are_long_and_as_high_as_hills() {
        let at = |i: i32| DVec3::new(f64::from(i) * 0.377, f64::from(i % 89) * 0.31, f64::from(i % 97) * 0.23);
        let run = DVec3::new(0.6, 0., 0.8);
        let spread = |f: &dyn Fn(DVec3) -> f64| ((0..20_000).map(|i| f(at(i)).powi(2)).sum::<f64>() / 20_000.).sqrt();
        let plain = spread(&|p| hills(p, 7));
        for long in [2., 3., 5., 8., 12.] {
            let ratio = spread(&|p| streaks(p, run, long, 7)) / plain;
            println!("stretch {long}: height {ratio:.3}");
            assert!((0.85..1.15).contains(&ratio), "{long}: {ratio}");
        }
        // It changes slowly along the run and as fast as ever across it.
        let change = |step: DVec3, f: &dyn Fn(DVec3) -> f64| spread(&|p| f(p + step) - f(p));
        let across = DVec3::new(0.8, 0., -0.6) * 0.25;
        for f in [&|p| streaks(p, run, 6., 7) as f64, &|p| plates(p, run, 6., 7)] as [&dyn Fn(DVec3) -> f64; 2] {
            assert!(change(run * 0.25, f) * 2.5 < change(across, f), "{} {}", change(run * 0.25, f), change(across, f));
        }
    }
}
