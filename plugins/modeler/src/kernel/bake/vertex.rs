//! Colours for the vertices of a cheap mesh, for a surface without textures.
//!
//! The player blends the colours of a triangle's corners, so the colour that a
//! detailed surface has right at a vertex is not the best one for it. Each
//! vertex gets the colour that makes the blend come nearest to the detailed
//! surface everywhere, by least squares over samples of all triangles
//! (Kavan, Bargteil and Sloan, "Least Squares Vertex Baking", 2011).
use crate::kernel::mesh::Mesh;
use rayon::prelude::*;
use std::collections::HashMap;

/// How much neighbours pull at each other, against samples. It settles
/// vertices that few samples speak for.
const CALM: f32 = 0.002;

/// Places on a triangle, evenly spread, the shares of its second and third
/// corner.
pub fn places(count: usize) -> impl Iterator<Item = [f32; 2]> {
    // Steps of the plastic number fill a square evenly for any count.
    (0..count).map(|i| {
        let [u, v] = [0.754_877_7, 0.569_840_3].map(|s: f64| (0.5 + s * (i + 1) as f64).fract() as f32);
        if u + v > 1. { [1. - u, 1. - v] } else { [u, v] }
    })
}

/// The best numbers for each vertex. `samples` has for each triangle that
/// counts the places and what the surface shows there. Vertices of other
/// triangles get None.
pub fn fit(mesh: &Mesh, samples: &[(u32, Vec<([f32; 2], [f32; 4])>)]) -> Vec<Option<[f32; 4]>> {
    // A seam in the UVs is no seam in the colour, but a hard edge may be one.
    let mut known: HashMap<[u32; 6], u32> = HashMap::new();
    let same: Vec<u32> = (0..mesh.positions.len())
        .map(|i| {
            let n = mesh.normals.get(i).copied().unwrap_or_default();
            let [[a, b, c], [d, e, f]] = [mesh.positions[i], n].map(|v| v.to_array().map(|x| (x + 0.).to_bits()));
            let next = known.len() as u32;
            *known.entry([a, b, c, d, e, f]).or_insert(next)
        })
        .collect();
    let n = known.len();
    let mut rows: Vec<HashMap<u32, f32>> = vec![HashMap::new(); n];
    let mut want = vec![[0f32; 4]; n];
    for (t, list) in samples {
        let tri = mesh.triangles[*t as usize].map(|i| same[i as usize]);
        let share = mesh.cross(*t as usize).length() as f32 / list.len().max(1) as f32;
        for (at, value) in list {
            let w = [1. - at[0] - at[1], at[0], at[1]];
            for i in 0..3 {
                (0..4).for_each(|c| want[tri[i] as usize][c] += w[i] * value[c] * share);
                (0..3).for_each(|j| *rows[tri[i] as usize].entry(tri[j]).or_default() += w[i] * w[j] * share);
            }
        }
        let calm = share * list.len() as f32 * CALM;
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            for (a, b) in [(tri[i], tri[j]), (tri[j], tri[i])] {
                *rows[a as usize].entry(a).or_default() += calm;
                *rows[a as usize].entry(b).or_default() -= calm;
            }
        }
    }
    let rows: Vec<Vec<(u32, f32)>> = rows
        .into_iter()
        .map(|r| {
            let mut r: Vec<_> = r.into_iter().collect();
            r.sort_unstable_by_key(|x| x.0);
            r
        })
        .collect();
    let found: Vec<Vec<f32>> = (0..4).into_par_iter().map(|c| solve(&rows, &want.iter().map(|w| w[c]).collect::<Vec<_>>())).collect();
    same.iter().map(|&i| (!rows[i as usize].is_empty()).then(|| [0, 1, 2, 3].map(|c| found[c][i as usize].clamp(0., 1.)))).collect()
}

/// Conjugate gradients, with the diagonal as a first guess of the inverse.
fn solve(rows: &[Vec<(u32, f32)>], want: &[f32]) -> Vec<f32> {
    let times = |x: &[f64]| -> Vec<f64> { rows.iter().map(|r| r.iter().map(|(j, a)| f64::from(*a) * x[*j as usize]).sum()).collect() };
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let first: Vec<f64> = rows.iter().zip(0..).map(|(r, i)| r.iter().find(|x| x.0 == i).map_or(0., |x| 1. / f64::from(x.1).max(1e-30))).collect();
    let mut x: Vec<f64> = want.iter().zip(&first).map(|(w, f)| f64::from(*w) * f).collect();
    let mut r: Vec<f64> = times(&x).iter().zip(want).map(|(a, w)| f64::from(*w) - a).collect();
    let mut z: Vec<f64> = r.iter().zip(&first).map(|(a, b)| a * b).collect();
    let mut way = z.clone();
    let mut left = dot(&r, &z);
    let enough = left * 1e-12;
    for _ in 0..200 {
        if left <= enough.max(1e-30) {
            break;
        }
        let along = times(&way);
        let step = left / dot(&way, &along).max(1e-300);
        x.iter_mut().zip(&way).for_each(|(x, w)| *x += step * w);
        r.iter_mut().zip(&along).for_each(|(r, a)| *r -= step * a);
        z = r.iter().zip(&first).map(|(a, b)| a * b).collect();
        let next = dot(&r, &z);
        way = z.iter().zip(&way).map(|(z, w)| z + w * next / left).collect();
        left = next;
    }
    x.into_iter().map(|x| x as f32).collect()
}
