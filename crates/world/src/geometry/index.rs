//! Immutable bounding-volume hierarchy for metre-space point data. Payloads
//! stay in the caller's storage. Build once, then reuse for bounded batches.
use crate::Result;
use serde::{Deserialize, Serialize};
const LEAF: usize = 16;

#[derive(Clone, Debug)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],
    first: usize,
    end: usize,
    // Preorder successor beyond the entire subtree. Intersecting internal
    // nodes descend to their first child without allocating a search stack.
    skip: usize,
}
#[derive(Clone, Debug, Default)]
pub struct PointIndex {
    nodes: Vec<Node>,
    order: Vec<usize>,
    positions: Vec<[f32; 3]>,
}
#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueryStats {
    pub indexed: usize,
    pub visited_nodes: usize,
    /// Number of origins checked inside overlapping leaves, before filters.
    pub candidates: usize,
}

impl PointIndex {
    /// Returned indices refer to the input enumeration order. Equal split
    /// coordinates are ordered by input index for cross-platform stability.
    pub fn new(points: impl IntoIterator<Item = [f32; 3]>) -> Result<Self> {
        let positions: Vec<_> = points.into_iter().collect();
        if positions.iter().flatten().any(|v| !v.is_finite()) {
            return Err("Point index requires finite origins".into());
        }
        let n = positions.len();
        let mut index = Self {
            nodes: Vec::with_capacity(n.div_ceil(LEAF) * 2),
            positions,
            order: (0..n).collect(),
        };
        if n > 0 {
            index.build(0, n);
        }
        Ok(index)
    }
    fn build(&mut self, first: usize, end: usize) {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for &i in &self.order[first..end] {
            for d in 0..3 {
                let v = self.positions[i][d];
                min[d] = min[d].min(v);
                max[d] = max[d].max(v);
            }
        }
        let slot = self.nodes.len();
        self.nodes.push(Node {
            min,
            max,
            first,
            end,
            skip: slot + 1,
        });
        if end - first > LEAF {
            let axis = (0..3)
                .max_by(|&a, &b| (max[a] - min[a]).total_cmp(&(max[b] - min[b])))
                .unwrap();
            let half = (end - first) / 2;
            self.order[first..end].select_nth_unstable_by(half, |&a, &b| {
                self.positions[a][axis]
                    .total_cmp(&self.positions[b][axis])
                    .then(a.cmp(&b))
            });
            self.build(first, first + half);
            self.build(first + half, end);
            self.nodes[slot].skip = self.nodes.len();
        }
    }
    /// Closed XYZ bounds. Infinite bounds may be used for projected queries.
    /// Empty or NaN intervals are empty. The caller determines final hit order.
    pub fn visit(
        &self,
        min: [f64; 3],
        max: [f64; 3],
        mut hit: impl FnMut(usize, [f32; 3]),
    ) -> QueryStats {
        let mut stats = QueryStats {
            indexed: self.order.len(),
            ..Default::default()
        };
        if !(0..3).all(|d| min[d] <= max[d]) {
            return stats;
        }
        let mut i = 0;
        while let Some(n) = self.nodes.get(i) {
            stats.visited_nodes += 1;
            if (0..3).any(|d| f64::from(n.max[d]) < min[d] || f64::from(n.min[d]) > max[d]) {
                i = n.skip;
                continue;
            }
            i += 1;
            if n.skip != i {
                continue;
            }
            stats.candidates += n.end - n.first;
            for &j in &self.order[n.first..n.end] {
                let p = self.positions[j];
                if (0..3).all(|d| min[d] <= f64::from(p[d]) && f64::from(p[d]) <= max[d]) {
                    hit(j, p);
                }
            }
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visits_match_brute_force_including_ties_and_planar_search() {
        let points = (0..2048)
            .map(|i| {
                [
                    (i % 8) as f32,
                    ((i * 117) % 29) as f32,
                    ((i * 53) % 70) as f32,
                ]
            })
            .collect::<Vec<_>>();
        let index = PointIndex::new(points.clone()).unwrap();
        for dim in 0..4 {
            for l in 0..33 {
                let mut min = [3., l as f64, 11.5];
                let mut max = [5., l as f64 + 1., 22.];
                if dim < 3 {
                    min[dim] = f64::NEG_INFINITY;
                    max[dim] = f64::INFINITY;
                }
                let mut hits = vec![];
                let stats = index.visit(min, max, |i, p| {
                    assert_eq!(points[i], p);
                    hits.push(i);
                });
                hits.sort_unstable();
                let expected = points
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        (0..3)
                            .all(|d| (min[d]..=max[d]).contains(&f64::from(p[d])))
                            .then_some(i)
                    })
                    .collect::<Vec<_>>();
                assert_eq!(hits, expected);
                assert_eq!(stats.indexed, points.len());
                assert!(stats.candidates < points.len() / 2);
            }
        }
    }
    #[test]
    fn prunes_shared_x_stacks_and_handles_empty_data() {
        assert!(PointIndex::new([[0., 0., f32::NAN]]).is_err());
        let empty = PointIndex::new([]).unwrap();
        assert_eq!(
            empty.visit([0.; 3], [0.; 3], |_, _| unreachable!()),
            QueryStats::default()
        );
        let index = PointIndex::new((0..8192).map(|i| [0., i as f32, 0.])).unwrap();
        let mut hits = vec![];
        let stats = index.visit([0., 736., 0.], [0., 736., 0.], |i, _| hits.push(i));
        assert_eq!(hits, [736]);
        assert!(stats.candidates <= LEAF);
        assert!(stats.visited_nodes < 24);
        let outside = index.visit([99.; 3], [128.; 3], |_, _| unreachable!());
        assert_eq!(outside.candidates, 0);
        assert_eq!(outside.visited_nodes, 1);
    }
}
