//! Weights that settle like heat. Every point is warmed by its own nearest
//! bone and passes warmth to its neighbours, after Baran and Popović,
//! "Automatic Rigging and Animation of 3D Characters" (2007). Because each
//! bone sees the same surface, the weights of all bones add up to one.
use crate::kernel::solid::Solid;
use rayon::prelude::*;

/// The surface as a network of points and how well warmth flows between them.
pub struct Net {
    starts: Vec<u32>,
    links: Vec<(u32, f64)>,
    pub area: Vec<f64>,
}

impl Net {
    pub fn new(solid: &Solid) -> Self {
        let n = solid.points.len();
        let mut edges: Vec<(u32, u32, f64)> = vec![];
        let mut area = vec![0.; n];
        for t in 0..solid.triangles.len() {
            let (c, p) = (solid.triangles[t], solid.corners(t));
            let twice = solid.cross(t).length();
            for k in 0..3 {
                area[c[k] as usize] += twice / 6.;
                let (a, b, o) = (c[k], c[(k + 1) % 3], p[(k + 2) % 3]);
                // Half the cotangent of the angle across the edge.
                let flow = (p[k] - o).dot(p[(k + 1) % 3] - o) / twice.max(1e-300) * 0.5;
                edges.extend([(a, b, flow), (b, a, flow)]);
            }
        }
        edges.sort_unstable_by_key(|e| (e.0, e.1));
        let mut starts = vec![0; n + 1];
        let mut links = vec![];
        for run in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            // Negative flow would let weights leave the range from 0 to 1. A
            // sliver must not weld two points together either.
            let mut flows: Vec<f64> = run.iter().map(|e| e.2).collect();
            flows.sort_by(f64::total_cmp);
            links.push((run[0].1, flows.iter().sum::<f64>().clamp(0.02, 20.)));
            starts[run[0].0 as usize + 1] += 1;
        }
        for i in 0..n {
            starts[i + 1] += starts[i];
        }
        Self { starts, links, area }
    }
    pub fn around(&self, i: usize) -> &[(u32, f64)] {
        &self.links[self.starts[i] as usize..self.starts[i + 1] as usize]
    }

    /// Solve for each source at once. `pull` says how strongly every point
    /// holds to its own source, and `sources` lists what each point is held
    /// to, for one bone after another.
    pub fn settle(&self, pull: &[f64], sources: &[Vec<f64>]) -> Vec<Vec<f64>> {
        let n = self.area.len();
        let hold: Vec<f64> = (0..n).map(|i| self.area[i].max(1e-300) * pull[i]).collect();
        let diagonal: Vec<f64> = (0..n).map(|i| hold[i] + self.around(i).iter().map(|l| l.1).sum::<f64>()).collect();
        let apply = |x: &[f64], out: &mut [f64]| {
            for i in 0..n {
                out[i] = diagonal[i] * x[i] - self.around(i).iter().map(|&(j, w)| w * x[j as usize]).sum::<f64>();
            }
        };
        sources
            .par_iter()
            .map(|p| {
                // Conjugate gradients, each point scaled by its diagonal.
                let mut x = p.clone();
                let mut q = vec![0.; n];
                apply(&x, &mut q);
                let mut r: Vec<f64> = (0..n).map(|i| hold[i] * p[i] - q[i]).collect();
                let mut z: Vec<f64> = (0..n).map(|i| r[i] / diagonal[i]).collect();
                let mut d = z.clone();
                let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
                let mut rz = dot(&r, &z);
                let stop = 1e-10 * (0..n).map(|i| diagonal[i]).sum::<f64>() / n as f64;
                for _ in 0..600 {
                    if rz <= stop {
                        break;
                    }
                    apply(&d, &mut q);
                    let a = rz / dot(&d, &q);
                    for i in 0..n {
                        x[i] += a * d[i];
                        r[i] -= a * q[i];
                        z[i] = r[i] / diagonal[i];
                    }
                    let next = dot(&r, &z);
                    let b = next / rz;
                    rz = next;
                    for i in 0..n {
                        d[i] = z[i] + b * d[i];
                    }
                }
                x.iter_mut().for_each(|v| *v = v.clamp(0., 1.));
                x
            })
            .collect()
    }
}
