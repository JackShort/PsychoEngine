//! Score candidate cuts by surface area for scenes with many rotated pieces.
//! This only reorders leaves. No simplified boxes replace the submitted ones.
use super::{BoxProxy, Vec3, mid};
const N: usize = 8;

#[derive(Clone, Copy)]
struct Bin {
    lo: Vec3,
    hi: Vec3,
    count: usize,
}

impl Bin {
    const EMPTY: Self = Self {
        lo: Vec3::splat(f32::MAX),
        hi: Vec3::splat(-f32::MAX),
        count: 0,
    };
    fn union(&mut self, other: Self) {
        self.lo = self.lo.min(other.lo);
        self.hi = self.hi.max(other.hi);
        self.count += other.count;
    }
    fn cost(self) -> f32 {
        let v = self.hi - self.lo;
        (v.x * v.y + v.y * v.z + v.z * v.x) * self.count as f32
    }
}

pub(super) fn split(leaves: &mut [BoxProxy], lo: Vec3, hi: Vec3) -> Option<usize> {
    if leaves.len() < 4 {
        return None;
    }
    let scale = Vec3::splat(N as f32) / (hi - lo).max(Vec3::splat(0.001));
    let mut bins = [[Bin::EMPTY; N]; 3];
    for b in leaves.iter() {
        let item = Bin {
            lo: Vec3::from_slice(&b.min),
            hi: Vec3::from_slice(&b.max),
            count: 1,
        };
        let slot = (mid(b) - lo) * scale;
        for a in 0..3 {
            bins[a][(slot[a] as usize).min(N - 1)].union(item);
        }
    }
    let mut best = f32::INFINITY;
    let mut chosen = None;
    // Bound depth even for very large, thin or overlapping shapes.
    let minimum = leaves.len().div_ceil(8);
    for (axis, mut row) in bins.into_iter().enumerate() {
        let mut right = [Bin::EMPTY; N];
        right[N - 1] = row[N - 1];
        for k in (1..N - 1).rev() {
            let mut r = right[k + 1];
            r.union(row[k]);
            right[k] = r;
        }
        for k in 1..N {
            let left = row[k - 1];
            row[k].union(left);
            if left.count < minimum || right[k].count < minimum {
                continue;
            }
            let cost = left.cost() + right[k].cost();
            if cost < best {
                best = cost;
                chosen = Some((axis, k, left.count));
            }
        }
    }
    let (axis, cut, expected) = chosen?;
    let mut left = 0;
    for i in 0..leaves.len() {
        let slot = (mid(&leaves[i])[axis] - lo[axis]) * scale[axis];
        if slot < cut as f32 {
            leaves.swap(i, left);
            left += 1;
        }
    }
    if left != expected {
        return None;
    }
    Some(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_split_preserves_every_tag_and_hit_for_oblique_rays() {
        let mut rng = super::super::Dice::new(419);
        let mut data = vec![];
        for i in 0..512 {
            let c = Vec3::new(rng.f(-9., 9.), rng.f(0., 2.), rng.f(-3., 3.));
            let r = Vec3::new(rng.f(0.1, 4.), rng.f(0.04, 0.38), rng.f(0.05, 0.7));
            let mut leaf = BoxProxy::bounds(c - r, c + r, Vec3::ONE, 0, i as f32);
            leaf.min[3] = -((i + 2) as f32);
            data.push(leaf)
        }
        // A static prefix already occupies some rows. Escape addresses
        // and private plane tags must stay absolute after permutation.
        let mut hierarchy = vec![BoxProxy::default(); 15];
        super::super::flatten_impl::<true>(&mut hierarchy, &mut data.clone(), data.len());
        assert_eq!(hierarchy.len(), 15 + 2 * data.len() - 1);
        let mut leaves = 0;
        for (i, n) in hierarchy.iter().enumerate().skip(15) {
            let end = n.min[3] as usize;
            assert!(end > i && end <= hierarchy.len());
            if n.max[3] >= 2. {
                assert_eq!(end, i + 1);
                assert_eq!(n.max[3], n.albedo[3] + 2.);
                leaves += 1
            }
        }
        assert_eq!(leaves, data.len());
        for _ in 0..256 {
            let o = Vec3::new(rng.f(-14., 14.), rng.f(-4., 5.), rng.f(-14., 14.));
            let inv = (Vec3::new(rng.f(-10., 10.), rng.f(0., 2.), rng.f(-4., 4.)) - o).recip();
            let hit = |p: &BoxProxy| {
                let a = (Vec3::from_slice(&p.min) - o) * inv;
                let b = (Vec3::from_slice(&p.max) - o) * inv;
                a.min(b).max_element().max(0.) <= a.max(b).min_element().min(1.)
            };
            let expected: Vec<_> = data
                .iter()
                .filter(|n| hit(n))
                .map(|n| n.max[3] as usize)
                .collect();
            let mut actual = vec![];
            let mut i = 15;
            while i < hierarchy.len() {
                let item = &hierarchy[i];
                if !hit(item) {
                    i = item.min[3] as usize;
                    continue;
                }
                if item.max[3] > 0. {
                    actual.push(item.albedo[3] as usize);
                }
                i += 1;
            }
            actual.sort_unstable();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn keeps_a_small_edge_cluster_separate_until_the_last_four_leaves() {
        let mut boxes = [BoxProxy::bounds(Vec3::ZERO, Vec3::ONE, Vec3::ONE, 1, 0.); 4];
        boxes[1] = BoxProxy::bounds(Vec3::splat(10.), Vec3::splat(11.), Vec3::ONE, 1, 0.);
        let hi = Vec3::splat(11.);
        assert_eq!(split(&mut boxes, Vec3::ZERO, hi), Some(3));
        assert_eq!(split(&mut boxes[1..], Vec3::ZERO, hi), None);
    }

    #[test]
    fn split_dense_group_without_mixing_ends() {
        let box_at =
            |x: f32| BoxProxy::bounds(Vec3::splat(x), Vec3::splat(x + 1.), Vec3::ONE, 1, 0.);
        let mut v = [box_at(1.); 64];
        for i in (0..64).step_by(4) {
            v[i] = box_at(9.);
        }
        let n = split(&mut v, Vec3::ONE, Vec3::splat(10.)).unwrap();
        assert_eq!(n, 48);
        assert!(v[..n].iter().all(|b| b.min[0] == 1.));
        assert!(v[n..].iter().all(|b| b.min[0] == 9.));
        assert_eq!(split(&mut v[n..], Vec3::splat(9.), Vec3::splat(10.)), None);
    }
}
