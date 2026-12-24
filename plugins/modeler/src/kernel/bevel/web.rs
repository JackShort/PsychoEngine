//! Smooth patches for corners that no simple surface fits. The inner points
//! take the shape of a thin plate that leaves every strip in the strip's own
//! direction (Botsch and Kobbelt, "An intuitive framework for real-time
//! freeform modeling", 2004).
use super::plan::Plan;
use glam::DVec3;
use std::f64::consts::TAU;

/// One point the plate bends at: its neighbours and itself, with weights that
/// add up to nothing.
type Bend = Vec<(Knot, f64)>;
#[derive(Clone, Copy)]
enum Knot {
    Fixed(DVec3),
    Free(usize),
}

impl Plan<'_> {
    /// `sides` go round a gap counter-clockwise from outside, each with as
    /// many steps, and share their end points. Rings of quads, each two steps
    /// shorter a side, run inwards from them.
    pub fn web(&mut self, sides: &[Vec<u32>], way: impl Fn(&Self, u32) -> DVec3) -> Vec<[u32; 3]> {
        let (n, m) = (sides.len(), sides[0].len() - 1);
        let outer: Vec<u32> = sides.iter().flat_map(|s| &s[..m]).copied().collect();
        // Points of each ring, counted from the corner where side 0 starts.
        let sizes: Vec<usize> = (0..=m / 2).map(|j| m - 2 * j).collect();
        let mut first = vec![0; sizes.len()];
        let mut count = 0;
        for j in 1..sizes.len() {
            first[j] = count;
            count += (n * sizes[j]).max(1);
        }
        let place = |j: usize, i: usize| {
            let round = (n * sizes[j]).max(1);
            if j == 0 { Knot::Fixed(self.at(outer[i % round])) } else { Knot::Free(first[j] + i % round) }
        };
        let middle = outer.iter().map(|&i| self.at(i)).sum::<DVec3>() / outer.len() as f64;
        let mut bends: Vec<Bend> = vec![];
        for (j, &size) in sizes.iter().enumerate() {
            if size == 0 {
                let mut b: Bend = (0..n).map(|k| (place(j - 1, 2 * k + 1), 4. / n as f64)).collect();
                b.push((place(j, 0), -4.));
                bends.push(b);
                continue;
            }
            for (i, &rim) in outer.iter().enumerate().take(n * size) {
                let (k, step) = (i / size, i % size);
                let round = n * size;
                let mut b: Bend = vec![(place(j, i + 1), 1.), (place(j, i + round - 1), 1.), (place(j, i), -4.)];
                // Each ring starts one step in from the corner of the last.
                let outward = |i: usize| place(j - 1, i + 2 * k + 1);
                match (j, step) {
                    (0, 0) => continue,
                    (0, _) => {
                        let p = self.at(rim);
                        b.push((Knot::Fixed(p - way(self, rim) * (p.distance(middle) * 2.2 / m as f64)), 1.));
                    }
                    (_, 0) => b.extend([(outward(i), 1.), (outward(i + n * sizes[j - 1] - 2), 1.)]),
                    _ => b.push((outward(i), 1.)),
                }
                if step > 0 {
                    b.push((if size > 2 { place(j + 1, i - 2 * k - 1) } else if size == 2 { place(j + 1, 0) } else { place(j, i) }, 1.));
                }
                bends.push(b);
            }
        }
        let inner: Vec<u32> = relax(&bends, count, middle).into_iter().map(|p| self.free(p)).collect();
        let id = |j: usize, i: usize| {
            let round = (n * sizes[j]).max(1);
            if j == 0 { outer[i % round] } else { inner[first[j] + i % round] }
        };
        let mut out = vec![];
        for j in 1..sizes.len() {
            let (big, small) = (sizes[j - 1], sizes[j]);
            for k in 0..n {
                let corner = k * big;
                out.extend(self.quad([id(j - 1, corner + n * big - 1), id(j - 1, corner), id(j - 1, corner + 1), id(j, k * small)]));
                for i in 1..big - 1 {
                    out.extend(self.quad([id(j - 1, corner + i), id(j - 1, corner + i + 1), id(j, k * small + i), id(j, k * small + i - 1)]));
                }
            }
        }
        let last = sizes.len() - 1;
        if sizes[last] == 1 {
            let ring: Vec<u32> = (0..n).map(|i| id(last, i)).collect();
            out.extend(self.level(&ring, None).unwrap_or_else(|| (1..n - 1).map(|i| [ring[0], ring[i], ring[i + 1]]).collect()));
        }
        out
    }

    /// Rings of as many points as the outline has, around a shared top.
    pub fn dome(&mut self, ring: &[u32], way: impl Fn(&Self, u32) -> DVec3) -> Vec<[u32; 3]> {
        let c = ring.len();
        let steps = (self.settings.segments as usize / 2 + 1).max(2);
        let middle = ring.iter().map(|&i| self.at(i)).sum::<DVec3>() / c as f64;
        // Ring `r` lies r steps from the top, and the outline `steps` steps.
        let place = |r: usize, i: usize| match r {
            0 => Knot::Free(0),
            _ if r == steps => Knot::Fixed(self.at(ring[i % c])),
            _ => Knot::Free(1 + (r - 1) * c + i % c),
        };
        // The Laplacian in polar coordinates.
        let mut bends: Vec<Bend> = vec![(0..c).map(|i| (place(1, i), 4. / c as f64)).chain([(place(0, 0), -4.)]).collect()];
        for r in 1..=steps {
            let x = r as f64;
            let turn = (c as f64 / TAU / x).powi(2).min(4.);
            for (i, &rim) in ring.iter().enumerate().take(c) {
                let outward = if r < steps {
                    place(r + 1, i)
                } else {
                    let p = self.at(rim);
                    Knot::Fixed(p - way(self, rim) * (p.distance(middle) * 1.1 / x))
                };
                bends.push(vec![
                    (outward, 1. + 0.5 / x),
                    (place(r - 1, i), 1. - 0.5 / x),
                    (place(r, i + 1), turn),
                    (place(r, i + c - 1), turn),
                    (place(r, i), -2. - 2. * turn),
                ]);
            }
        }
        let inner: Vec<u32> = relax(&bends, 1 + (steps - 1) * c, middle).into_iter().map(|p| self.free(p)).collect();
        let id = |r: usize, i: usize| if r == steps { ring[i % c] } else { inner[1 + (r - 1) * c + i % c] };
        let mut out = vec![];
        for r in 1..steps {
            for i in 0..c {
                out.extend(self.quad([id(r + 1, i), id(r + 1, i + 1), id(r, i + 1), id(r, i)]));
            }
        }
        out.extend((0..c).map(|i| [id(1, i), id(1, i + 1), inner[0]]));
        out
    }
}

/// Free points for which the squares of all bends add up to the least, by
/// conjugate gradients.
fn relax(bends: &[Bend], count: usize, start: DVec3) -> Vec<DVec3> {
    let apply = |x: &[DVec3], fixed: bool| -> Vec<DVec3> {
        let bent = bends.iter().map(|b| {
            b.iter()
                .map(|&(k, w)| match k {
                    Knot::Free(i) => x[i] * w,
                    Knot::Fixed(p) if fixed => p * w,
                    Knot::Fixed(_) => DVec3::ZERO,
                })
                .sum::<DVec3>()
        });
        let mut out = vec![DVec3::ZERO; count];
        for (b, v) in bends.iter().zip(bent) {
            for &(k, w) in b {
                if let Knot::Free(i) = k {
                    out[i] += v * w;
                }
            }
        }
        out
    };
    let dot = |a: &[DVec3], b: &[DVec3]| a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum::<f64>();
    let mut x = vec![start; count];
    let mut r: Vec<DVec3> = apply(&x, true).into_iter().map(|g| -g).collect();
    let mut d = r.clone();
    let mut size = dot(&r, &r);
    let goal = size * 1e-20;
    for _ in 0..(4 * count).clamp(20, 4000) {
        if size <= goal || size == 0. {
            break;
        }
        let q = apply(&d, false);
        let step = size / dot(&d, &q);
        for i in 0..count {
            x[i] += d[i] * step;
            r[i] -= q[i] * step;
        }
        let next = dot(&r, &r);
        for i in 0..count {
            d[i] = r[i] + d[i] * (next / size);
        }
        size = next;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_plate_between_level_points_is_flat() {
        // Nine points in a line, the outer four fixed on a slope.
        let at = |i: usize| match i {
            0 | 1 | 7 | 8 => Knot::Fixed(DVec3::new(i as f64, 2. * i as f64, 0.)),
            _ => Knot::Free(i - 2),
        };
        let bends: Vec<Bend> = (1..8).map(|i| vec![(at(i - 1), 1.), (at(i), -2.), (at(i + 1), 1.)]).collect();
        for (i, p) in relax(&bends, 5, DVec3::Z).into_iter().enumerate() {
            assert!(p.distance(DVec3::new(i as f64 + 2., 2. * i as f64 + 4., 0.)) < 1e-6, "{p}");
        }
    }
}
