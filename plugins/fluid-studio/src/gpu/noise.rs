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
}
