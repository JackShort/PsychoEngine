//! Which bone is nearest when walking through the body. A plain distance would
//! let a hand that hangs beside the hip pull on the hip. After Dionne and de
//! Lasa, "Geodesic Voxel Binding for Production Character Meshes" (2013), a
//! wave runs from every bone through a grid of the solid's inside. Outside it
//! moves slowly, so loose pieces and bones outside the skin still get an
//! answer.
use crate::kernel::solid::Bounds;
use glam::{DVec3, IVec3};
use std::{cmp::Reverse, collections::BinaryHeap};

/// Voxels along the longest side.
const FINE: f64 = 110.;
const MOST: f64 = 1_500_000.;
/// How much further a step outside the body counts.
const AWAY: f64 = 6.;

pub struct Voxels {
    origin: DVec3,
    pub size: f64,
    n: IVec3,
    inside: Vec<bool>,
    /// Walking distance to the nearest bone, and that bone.
    distance: Vec<f64>,
    bone: Vec<u16>,
}

impl Voxels {
    /// `triangles` belong to closed solids and may overlap.
    pub fn new(triangles: &[[DVec3; 3]], bones: &[[DVec3; 2]]) -> Self {
        let all = triangles.iter().flatten().chain(bones.iter().flatten()).copied();
        let b = Bounds::of(all).unwrap_or(Bounds { min: DVec3::ZERO, max: DVec3::ONE });
        let s = b.size().max(DVec3::splat(b.size().max_element() * 0.02));
        let size = (s.max_element() / FINE).max(libm::cbrt(s.x * s.y * s.z / MOST));
        // An odd count along X puts a layer on the middle, so left and right
        // get the same grid.
        let n = ((s / size).ceil().as_ivec3() + 3) | IVec3::ONE;
        let origin = b.center() - (n - 1).as_dvec3() * size * 0.5;
        let count = (n.x * n.y * n.z) as usize;
        let mut out = Self { origin, size, n, inside: vec![false; count], distance: vec![f64::INFINITY; count], bone: vec![0; count] };
        out.fill(triangles);
        out.walk(bones);
        out
    }
    fn slot(&self, p: IVec3) -> usize {
        ((p.z * self.n.y + p.y) * self.n.x + p.x) as usize
    }
    fn at(&self, i: usize) -> IVec3 {
        let i = i as i32;
        IVec3::new(i % self.n.x, i / self.n.x % self.n.y, i / (self.n.x * self.n.y))
    }
    fn middle(&self, p: IVec3) -> DVec3 {
        self.origin + p.as_dvec3() * self.size
    }
    fn cell(&self, p: DVec3) -> IVec3 {
        ((p - self.origin) / self.size).round().as_ivec3().clamp(IVec3::ZERO, self.n - 1)
    }

    /// Count crossings along X. A voxel is inside where the surface has been
    /// entered more often than left.
    fn fill(&mut self, triangles: &[[DVec3; 3]]) {
        let mut rows: Vec<Vec<(f64, i32)>> = vec![vec![]; (self.n.y * self.n.z) as usize];
        // Off the grid a little, so rays do not run along edges.
        let ray = |y: i32, z: i32| (self.origin.y + (f64::from(y) + 1.37e-4) * self.size, self.origin.z + (f64::from(z) + 2.11e-4) * self.size);
        for &[a, b, c] in triangles {
            let area = (b.y - a.y) * (c.z - a.z) - (b.z - a.z) * (c.y - a.y);
            if area == 0. {
                continue;
            }
            let (lo, hi) = (self.cell(a.min(b).min(c)), self.cell(a.max(b).max(c)));
            for z in lo.z..=hi.z {
                for y in lo.y..=hi.y {
                    let (py, pz) = ray(y, z);
                    let side = |p: DVec3, q: DVec3| ((q.y - p.y) * (pz - p.z) - (q.z - p.z) * (py - p.y)) / area;
                    let (u, v, w) = (side(b, c), side(c, a), side(a, b));
                    if u >= 0. && v >= 0. && w >= 0. {
                        rows[(z * self.n.y + y) as usize].push((a.x * u + b.x * v + c.x * w, if area > 0. { -1 } else { 1 }));
                    }
                }
            }
        }
        for (row, mut hits) in rows.into_iter().enumerate() {
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut depth, mut k) = (0, 0);
            for x in 0..self.n.x {
                let at = self.origin.x + f64::from(x) * self.size;
                while k < hits.len() && hits[k].0 <= at {
                    depth += hits[k].1;
                    k += 1;
                }
                self.inside[row * self.n.x as usize + x as usize] = depth > 0;
            }
        }
        // Parts thinner than a voxel still count, or they would fall apart.
        for t in triangles {
            for p in [(t[0] + t[1] + t[2]) / 3., (t[0] + t[1]) * 0.5, (t[1] + t[2]) * 0.5, (t[2] + t[0]) * 0.5] {
                let i = self.slot(self.cell(p));
                self.inside[i] = true;
            }
        }
    }

    fn walk(&mut self, bones: &[[DVec3; 2]]) {
        let mut open: BinaryHeap<Reverse<(u64, u16, u32)>> = BinaryHeap::new();
        // Positive numbers sort by their bits.
        let mut offer = |s: &mut Self, i: usize, d: f64, bone: u16| {
            if d < s.distance[i] || (d == s.distance[i] && bone < s.bone[i]) {
                (s.distance[i], s.bone[i]) = (d, bone);
                open.push(Reverse((d.to_bits(), bone, i as u32)));
            }
        };
        for (b, &[head, tail]) in bones.iter().enumerate() {
            let steps = (head.distance(tail) / self.size * 2.).ceil().max(1.) as u32;
            for k in 0..=steps {
                let c = self.cell(head.lerp(tail, f64::from(k) / f64::from(steps)));
                let d = to_bone(self.middle(c), [head, tail]);
                offer(self, self.slot(c), d, b as u16);
            }
        }
        let steps: Vec<(IVec3, f64)> = (0..27)
            .filter(|&k| k != 13)
            .map(|k| IVec3::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1))
            .map(|s| (s, s.as_dvec3().length() * self.size))
            .collect();
        while let Some(Reverse((bits, bone, i))) = open.pop() {
            let i = i as usize;
            if bits != self.distance[i].to_bits() || bone != self.bone[i] {
                continue;
            }
            let at = self.at(i);
            for &(step, length) in &steps {
                let to = at + step;
                if to.cmplt(IVec3::ZERO).any() || to.cmpge(self.n).any() {
                    continue;
                }
                let j = self.slot(to);
                let cost = if self.inside[i] && self.inside[j] { length } else { length * AWAY };
                let d = self.distance[i] + cost;
                if d < self.distance[j] || (d == self.distance[j] && bone < self.bone[j]) {
                    (self.distance[j], self.bone[j]) = (d, bone);
                    open.push(Reverse((d.to_bits(), bone, j as u32)));
                }
            }
        }
    }

    /// The walking distance to the nearest bone, and every bone that is the
    /// nearest one a few steps away through the body. Not across a gap, or a
    /// leg would hear from the hand beside it.
    pub fn near(&self, p: DVec3) -> (f64, Vec<u16>) {
        let c = self.cell(p);
        let spot = |k: usize| {
            let k = k as i32;
            let q = c + IVec3::new(k % 5 - 2, k / 5 % 5 - 2, k / 25 - 2);
            (!q.cmplt(IVec3::ZERO).any() && !q.cmpge(self.n).any()).then(|| self.slot(q))
        };
        const MIDDLE: usize = 62;
        let mut seen = [false; 125];
        let mut open = vec![MIDDLE];
        seen[MIDDLE] = true;
        let mut out: Vec<u16> = vec![];
        let mut least = f64::INFINITY;
        while let Some(k) = open.pop() {
            let Some(i) = spot(k) else { continue };
            let at = [k % 5, k / 5 % 5, k / 25];
            if at.iter().all(|x| (1..4).contains(x)) {
                least = least.min(self.distance[i]);
            }
            out.push(self.bone[i]);
            for (axis, step) in [1, 5, 25].into_iter().enumerate() {
                for to in [(at[axis] > 0).then(|| k - step), (at[axis] < 4).then_some(k + step)].into_iter().flatten() {
                    if !seen[to] && spot(to).is_some_and(|i| self.inside[i]) {
                        seen[to] = true;
                        open.push(to);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        (least, out)
    }
}

pub fn to_bone(p: DVec3, [head, tail]: [DVec3; 2]) -> f64 {
    let along = tail - head;
    let t = ((p - head).dot(along) / along.length_squared().max(1e-300)).clamp(0., 1.);
    p.distance(head + along * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::check::fixtures::block;
    fn faces(solids: &[crate::kernel::Solid]) -> Vec<[DVec3; 3]> {
        solids.iter().flat_map(|s| (0..s.triangles.len()).map(|t| s.corners(t))).collect()
    }
    #[test]
    fn the_wave_goes_around_a_gap() {
        // A horseshoe: two uprights joined at the top, a bone in the left one.
        let shape = [block([0.1, 1., 0.1], [-0.1, 0., 0.]), block([0.1, 1., 0.1], [0.1, 0., 0.]), block([0.3, 0.1, 0.1], [0., 0.5, 0.])];
        let bone = [DVec3::new(-0.1, -0.5, 0.), DVec3::new(-0.1, 0.4, 0.)];
        let v = Voxels::new(&faces(&shape), &[bone]);
        let foot = DVec3::new(0.1, -0.45, 0.);
        assert!(to_bone(foot, bone) < 0.21);
        assert!(v.near(foot).0 > 0.4, "{}", v.near(foot).0);
        assert!(v.near(DVec3::new(-0.05, 0., 0.05)).0 < 0.08);
    }
}
