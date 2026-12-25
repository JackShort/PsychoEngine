//! A tile of noise that has no sources or sinks, so that it stirs a gas
//! without squeezing it: the curl of smooth random potentials (Bridson,
//! Hourihan and Nordenstam 2007).

/// Cells along a side of the tile, and the size of its whirls in cells.
pub const EDGE: usize = 64;
pub const WHIRL: usize = 8;

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ x >> 16
}
/// Smooth and repeating: random values at every eighth cell with a cubic
/// spline between them.
fn potential(seed: u32) -> Vec<f32> {
    const N: usize = EDGE / WHIRL;
    let knot = |x: usize, y: usize, z: usize| (hash(seed ^ hash((x % N + N * (y % N + N * (z % N))) as u32 + 1)) as f32 / u32::MAX as f32) * 2. - 1.;
    let spline = |t: f32| {
        let (a, b, c) = (1. - t, t * t, t * t * t);
        [a * a * a / 6., (3. * c - 6. * b + 4.) / 6., (-3. * c + 3. * b + 3. * t + 1.) / 6., c / 6.]
    };
    let mut out = Vec::with_capacity(EDGE * EDGE * EDGE);
    for z in 0..EDGE {
        for y in 0..EDGE {
            for x in 0..EDGE {
                let w = [x, y, z].map(|c| spline((c % WHIRL) as f32 / WHIRL as f32));
                let mut sum = 0.;
                for (k, wz) in w[2].iter().enumerate() {
                    for (j, wy) in w[1].iter().enumerate() {
                        for (i, wx) in w[0].iter().enumerate() {
                            sum += wx * wy * wz * knot(x / WHIRL + i, y / WHIRL + j, z / WHIRL + k);
                        }
                    }
                }
                out.push(sum);
            }
        }
    }
    out
}
/// The curl in x, y and z with a mean square of 1, and plain noise of the same
/// kind in w.
pub fn tile(seed: u32) -> Vec<[f32; 4]> {
    let p: [Vec<f32>; 4] = std::array::from_fn(|i| potential(hash(seed.wrapping_mul(4).wrapping_add(i as u32 + 7))));
    let at = |v: &[f32], x: usize, y: usize, z: usize| v[x % EDGE + EDGE * (y % EDGE + EDGE * (z % EDGE))];
    let mut out = Vec::with_capacity(EDGE * EDGE * EDGE);
    for z in 0..EDGE {
        for y in 0..EDGE {
            for x in 0..EDGE {
                let dx = |v: &[f32]| at(v, x + 1, y, z) - at(v, x + EDGE - 1, y, z);
                let dy = |v: &[f32]| at(v, x, y + 1, z) - at(v, x, y + EDGE - 1, z);
                let dz = |v: &[f32]| at(v, x, y, z + 1) - at(v, x, y, z + EDGE - 1);
                out.push([dy(&p[2]) - dz(&p[1]), dz(&p[0]) - dx(&p[2]), dx(&p[1]) - dy(&p[0]), at(&p[3], x, y, z)]);
            }
        }
    }
    let count = out.len() as f64;
    let turning = (out.iter().map(|v| f64::from(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])).sum::<f64>() / count).sqrt() as f32;
    let plain = (out.iter().map(|v| f64::from(v[3] * v[3])).sum::<f64>() / count).sqrt() as f32;
    for v in &mut out {
        *v = [v[0] / turning, v[1] / turning, v[2] / turning, v[3] / plain];
    }
    out
}

/// Cells along a side of the tile of bumps, and bumps along it.
pub const FINE: usize = 128;
pub const BUMPS: usize = 8;
/// Their mean, which the shader knows too.
#[cfg(test)]
const MIDDLE: f32 = 0.7255;
/// Round bumps with sharp creases between them, as the heads of a cauliflower
/// have: 1 on top and 0 where three or four of them meet (after Worley 1996).
pub fn bumps() -> Vec<f32> {
    const N: i32 = BUMPS as i32;
    let of = |c: [i32; 3]| {
        let [x, y, z] = c.map(|c| c.rem_euclid(N) as u32);
        let n = x + 8 * (y + 8 * z);
        std::array::from_fn::<f32, 3, _>(|k| c[k] as f32 + (hash(hash(n + 1) ^ (k as u32 + 11)) as f32 / u32::MAX as f32))
    };
    let middles: Vec<[f32; 3]> = (0..(N + 2).pow(3)).map(|i| of([i % (N + 2) - 1, i / (N + 2) % (N + 2) - 1, i / (N + 2).pow(2) - 1])).collect();
    let at = |i: usize| (i as f32 + 0.5) * BUMPS as f32 / FINE as f32;
    let mut out = Vec::with_capacity(FINE.pow(3));
    for z in 0..FINE {
        for y in 0..FINE {
            for x in 0..FINE {
                let p = [at(x), at(y), at(z)];
                let c = p.map(|p| p as i32);
                let mut near = f32::MAX;
                for n in 0..27 {
                    let q = [c[0] + n % 3, c[1] + n / 3 % 3, c[2] + n / 9];
                    let m = middles[(q[0] + (N + 2) * (q[1] + (N + 2) * q[2])) as usize];
                    near = near.min((0..3).map(|k| (p[k] - m[k]).powi(2)).sum());
                }
                out.push((1. - near / 1.1).max(0.));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_noise_neither_squeezes_nor_drifts() {
        let t = tile(3);
        let at = |x: usize, y: usize, z: usize| t[x % EDGE + EDGE * (y % EDGE + EDGE * (z % EDGE))];
        let (mut most, mut sum) = (0f32, [0f64; 3]);
        for z in 0..EDGE {
            for y in 0..EDGE {
                for x in 0..EDGE {
                    let d = at(x + 1, y, z)[0] - at(x + EDGE - 1, y, z)[0] + at(x, y + 1, z)[1] - at(x, y + EDGE - 1, z)[1] + at(x, y, z + 1)[2] - at(x, y, z + EDGE - 1)[2];
                    most = most.max(d.abs());
                    (0..3).for_each(|k| sum[k] += f64::from(at(x, y, z)[k]));
                }
            }
        }
        assert!(most < 1e-4, "{most}");
        assert!(sum.iter().all(|s| s.abs() < 1.), "{sum:?}");
        assert_ne!(tile(3)[5], tile(4)[5]);
    }
    #[test]
    fn bumps_go_on_over_the_side_of_their_tile() {
        let t = bumps();
        let at = |x: usize, y: usize, z: usize| t[x % FINE + FINE * (y % FINE + FINE * (z % FINE))];
        let step = |x: usize| (0..FINE * FINE).map(|i| (at(x, i % FINE, i / FINE) - at(x + 1, i % FINE, i / FINE)).abs()).fold(0f32, f32::max);
        assert!(step(FINE - 1) < 1.5 * step(FINE / 2), "{} {}", step(FINE - 1), step(FINE / 2));
        let mean = t.iter().sum::<f32>() / t.len() as f32;
        assert!((mean - MIDDLE).abs() < 1e-3, "{mean}");
        assert!(t.iter().all(|v| (0. ..=1.).contains(v)));
    }
}
