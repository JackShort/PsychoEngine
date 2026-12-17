//! Greedy approximate convex decomposition. A clipped triangle belongs to
//! *both* children at the cut. A centroid partition would lose collision at
//! seams. Convex hulls give conservative coverage of each triangle fragment.
use super::*;
use hull::Hull;

type Triangle = [DVec3; 3];

fn cut_point(a: DVec3, b: DVec3, axis: usize, x: f64) -> DVec3 {
    let (lo, hi) = if a[axis] < b[axis] { (a, b) } else { (b, a) };
    let mut p = lo.lerp(hi, (x - lo[axis]) / (hi[axis] - lo[axis]));
    p[axis] = x;
    p
}
fn clip(t: Triangle, axis: usize, x: f64, upper: bool, out: &mut Vec<Triangle>) {
    let side = |p: DVec3| if upper { p[axis] >= x } else { p[axis] <= x };
    let mut polygon = [DVec3::ZERO; 4];
    let mut n = 0;
    let mut a = t[2];
    for b in t {
        if side(a) != side(b) {
            polygon[n] = cut_point(a, b, axis, x);
            n += 1;
        }
        if side(b) {
            polygon[n] = b;
            n += 1;
        }
        a = b;
    }
    for j in 2..n {
        let (a, b, c) = (polygon[0], polygon[j - 1], polygon[j]);
        if (b - a).cross(c - a).length_squared() > 1e-22 {
            out.push([a, b, c]);
        }
    }
}

fn split_at(tris: &[Triangle], axis: usize, x: f64) -> [Vec<Triangle>; 2] {
    let mut sets = [vec![], vec![]];
    for &t in tris {
        if t.iter().all(|p| p[axis] <= x) {
            sets[0].push(t)
        } else if t.iter().all(|p| p[axis] >= x) {
            sets[1].push(t)
        } else {
            clip(t, axis, x, false, &mut sets[0]);
            clip(t, axis, x, true, &mut sets[1]);
        }
    }
    sets
}

struct Group {
    hull: Hull,
    triangles: Vec<Triangle>,
}
impl Group {
    fn new(triangles: Vec<Triangle>, thickness: f64, budget: &mut Budget) -> Result<Self> {
        let points = triangles.iter().flatten().copied().collect();
        let hull = hull::build(points, thickness, budget)?;
        Ok(Self { hull, triangles })
    }
    fn candidates(&self, axis: usize) -> Vec<f64> {
        let mut values = self
            .triangles
            .iter()
            .flatten()
            .map(|p| p[axis])
            .collect::<Vec<_>>();
        values.sort_unstable_by(f64::total_cmp);
        values.dedup();
        let (lo, hi) = (values[0], *values.last().unwrap());
        let min_width = (hi - lo) * 0.02;
        let mut slots = vec![];
        if hi - lo < 0.002 {
            return slots;
        }
        let middle = (lo + hi) * 0.5;
        if values.len() <= 7 {
            slots.extend_from_slice(&values[1..values.len() - 1]);
        } else {
            let sections = if self.triangles.len() > 4096 { 2 } else { 4 };
            for section in 1..sections {
                let target = lo + (hi - lo) * section as f64 / sections as f64;
                if let Some(&value) = values
                    .iter()
                    .min_by(|&a, &b| (a - target).abs().total_cmp(&(b - target).abs()))
                {
                    slots.push(value)
                }
            }
        }
        if slots.iter().all(|x| (middle - x).abs() > min_width) {
            slots.push(middle)
        }
        slots.retain(|&x| x - lo >= min_width && hi - x >= min_width);
        slots.sort_unstable_by(f64::total_cmp);
        slots.dedup();
        slots
    }
    fn best(&self, opts: &FitSettings, budget: &mut Budget) -> Result<Option<Split>> {
        let mut best = None;
        let mut target = self.hull.volume * opts.tolerance;
        for axis in 0..3 {
            for x in self.candidates(axis) {
                budget.take(self.triangles.len())?;
                let [left, right] = split_at(&self.triangles, axis, x);
                if left.is_empty() || right.is_empty() {
                    continue;
                }
                let l = Group::new(left, opts.thickness, budget)?;
                let r = Group::new(right, opts.thickness, budget)?;
                // A coplanar remnant of a volumetric shell would add an
                // artificial slab at a cut. Prefer a different candidate.
                if !self.hull.padded && (l.hull.padded || r.hull.padded) {
                    continue;
                }
                let gain = self.hull.volume - (l.hull.volume + r.hull.volume);
                if gain > target + 1e-9 * self.hull.volume {
                    target = gain;
                    best = Some(Split {
                        gain,
                        children: [l, r],
                    });
                }
            }
        }
        Ok(best)
    }
}
struct Split {
    gain: f64,
    children: [Group; 2],
}

/// Weld duplicated render seams for connectivity without changing the source.
/// Distinct disconnected components can be separated even when all three
/// Cartesian projections overlap.
fn islands(triangles: &[Triangle], limit: usize) -> Option<Vec<Vec<Triangle>>> {
    use std::collections::BTreeMap;
    if limit < 2 {
        return None;
    }
    fn root(parents: &mut [usize], mut i: usize) -> usize {
        while parents[i] != i {
            parents[i] = parents[parents[i]];
            i = parents[i];
        }
        i
    }
    let mut lookup = BTreeMap::new();
    let mut parents = (0..triangles.len()).collect::<Vec<_>>();
    for (i, tri) in triangles.iter().enumerate() {
        for p in tri {
            let key = p.to_array().map(f64::to_bits);
            let previous = *lookup.entry(key).or_insert(i);
            let a = root(&mut parents, previous);
            let b = root(&mut parents, i);
            if a != b {
                parents[a.max(b)] = a.min(b)
            }
        }
    }
    let mut groups = BTreeMap::new();
    for (i, &t) in triangles.iter().enumerate() {
        groups
            .entry(root(&mut parents, i))
            .or_insert_with(Vec::new)
            .push(t);
        if groups.len() > limit {
            return None;
        }
    }
    if groups.len() < 2 {
        return None;
    }
    let mut result = groups.into_values().collect::<Vec<_>>();
    result.sort_by_cached_key(|rows| {
        rows.iter()
            .flatten()
            .map(|p| p.to_array().map(f64::to_bits))
            .min()
    });
    Some(result)
}

pub(super) fn decompose(
    triangles: Vec<Triangle>,
    opts: &FitSettings,
    budget: &mut Budget,
) -> Result<Vec<Hull>> {
    let root = Group::new(triangles, opts.thickness, budget)?;
    let mut leaves = vec![];
    if let Some(components) = islands(&root.triangles, opts.max_shapes) {
        let mut volume = 0.;
        for triangles in components {
            let group = Group::new(triangles, opts.thickness, budget)?;
            volume += group.hull.volume;
            leaves.push((group, None));
        }
        if volume >= root.hull.volume * (1. - opts.tolerance) {
            leaves.clear()
        }
    }
    if leaves.is_empty() {
        leaves.push((root, None));
    }
    let mut evaluated = 0;
    while leaves.len() < opts.max_shapes {
        for (group, proposal) in &mut leaves[evaluated..] {
            *proposal = group.best(opts, budget)?;
        }
        let Some((i, _)) = leaves
            .iter()
            .enumerate()
            .filter_map(|(i, (_, s))| Some((i, s.as_ref()?.gain)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            break;
        };
        let split = leaves.remove(i).1.unwrap();
        evaluated = leaves.len();
        leaves.extend(split.children.map(|g| (g, None)));
    }
    Ok(leaves.into_iter().map(|(part, _)| part.hull).collect())
}
