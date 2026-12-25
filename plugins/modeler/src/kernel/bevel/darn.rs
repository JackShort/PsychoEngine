//! Close an outline in space without new points, bending as little as
//! possible: the best triangulation of every stretch of the outline is built
//! from the best ones of shorter stretches (Barequet and Sharir, "Filling gaps
//! in the boundary of a polyhedron", 1995, with the angle weight of Liepa,
//! "Filling holes in meshes", 2003).
use glam::DVec3;

/// Triangles as places in `ring`, which turns counter-clockwise from outside.
pub fn darn(ring: &[DVec3]) -> Vec<[usize; 3]> {
    let n = ring.len();
    if n < 3 {
        return vec![];
    }
    let cross = |a: usize, b: usize, c: usize| (ring[b] - ring[a]).cross(ring[c] - ring[a]);
    // For the stretch from i to j: the sharpest bend, the area and the middle.
    let mut best = vec![(0., 0., usize::MAX); n * n];
    // How far two triangles are from lying level: 0 to 2.
    let bend = |a: DVec3, b: DVec3| 1. - a.normalize_or_zero().dot(b.normalize_or_zero());
    for span in 2..n {
        for i in 0..n - span {
            let j = i + span;
            let mut least = (f64::MAX, f64::MAX, usize::MAX);
            for k in i + 1..j {
                let here = cross(i, k, j);
                let (mut worst, mut area) = (0f64, here.length());
                for (a, b) in [(i, k), (k, j)] {
                    let part = best[a * n + b];
                    worst = worst.max(part.0);
                    area += part.1;
                    if part.2 != usize::MAX {
                        worst = worst.max(bend(here, cross(a, part.2, b)));
                    }
                }
                // Bends within a few degrees count as equal.
                let better = worst < least.0 - 1e-3 || worst < least.0 + 1e-3 && area < least.1;
                if better {
                    least = (worst, area, k);
                }
            }
            best[i * n + j] = least;
        }
    }
    let (mut out, mut stack) = (vec![], vec![(0, n - 1)]);
    while let Some((i, j)) = stack.pop() {
        if j - i < 2 {
            continue;
        }
        let k = best[i * n + j].2;
        out.push([i, k, j]);
        stack.extend([(i, k), (k, j)]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_folded_outline_is_folded_along_its_crease() {
        // Two squares that share the side from [1, 0, 0] to [1, 1, 0].
        let ring = [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [1., 1., 1.], [1., 1., 0.], [0., 1., 0.]].map(DVec3::from_array);
        let list = darn(&ring);
        assert_eq!(list.len(), 4);
        let area: f64 = list.iter().map(|t| (ring[t[1]] - ring[t[0]]).cross(ring[t[2]] - ring[t[0]]).length() / 2.).sum();
        assert!((area - 2.).abs() < 1e-9);
    }
}
