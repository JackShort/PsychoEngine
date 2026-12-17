//! Check the chosen fallback against the terminal surface alone. An
//! intermediate simplification in the original vote set can hide which
//! side of a crease will be exposed across a change of viewing angle.
use super::super::key;
use super::{Limits, Meshes, Point, Selection, normalize, survey};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

// A single angle can show a shared edge in front of a different shell.
// A second angle can separate the two. Only consider rare edge partners
// for which neither face has another witness in the first survey.
fn paired<T: Point>(vertices: &[T], detail: &[u32], chosen: &Selection) -> BTreeSet<usize> {
    let mut protect = BTreeSet::new();
    for (group, (faces, _)) in chosen.groups.iter().enumerate() {
        if !(3..=8).contains(&faces.len()) || !chosen.interior[group] {
            continue;
        }
        let mut edges = BTreeMap::new();
        for &id in faces {
            let i = usize::from(id);
            if i >= detail.len() / 3 || chosen.selected(i) || chosen.incident[i].len() != 1 {
                continue;
            }
            let points = key(vertices, &detail[3 * i..][..3]);
            if points[0] == points[1] || points[1] == points[2] {
                continue;
            }
            for [j, k, l] in [[0, 1, 2], [0, 2, 1], [1, 2, 0]] {
                if let Some((other, opposite)) =
                    edges.insert((points[j], points[k]), (i, points[l]))
                {
                    if opposite != points[l] {
                        protect.extend([other, i]);
                    }
                }
            }
        }
    }
    protect
}

/// A view of the original topology. Detail and owners exclude all
/// intermediate simplifications, even when the primary pass included them.
pub(in super::super) struct Remainder<'a, T> {
    pub vertices: &'a [T],
    pub low: &'a [u32],
    pub detail: &'a [u32],
    pub owners: &'a [usize],
    pub packed: &'a BTreeMap<u32, u32>,
}
impl<T: Point> Remainder<'_, T> {
    pub(in super::super) fn supplement(
        self,
        chosen: &Selection,
        extra: &mut [Vec<u32>],
        limits: Limits<'_>,
    ) {
        let Self {
            vertices,
            low,
            detail,
            owners,
            packed,
        } = self;
        let Limits {
            indices: allowances,
            checks: work,
            bytes,
            stride,
        } = limits;
        // A supplementary face has to fit *both* the local cap and the same
        // branch allowance as the primary selection. Never exchange a winner.
        let mut limit = low.len() / 18;
        if *bytes < 12 || *work == 0 || limit == 0 || !allowances.iter().any(|&b| b >= 3) {
            return;
        }
        let fallback = low
            .iter()
            .chain(extra.iter().flatten())
            .copied()
            .collect::<Vec<_>>();
        let Some(Meshes {
            points,
            low: base,
            high,
        }) = normalize(vertices, &fallback, detail)
        else {
            return;
        };
        let workers = std::thread::available_parallelism().map_or(1, usize::from);
        let Some(votes) = survey(&points, &base, &high, work, workers, true) else {
            return;
        };
        let mut witnesses = BTreeMap::new();
        for i in paired(vertices, detail, chosen) {
            witnesses.insert(i, 1u64);
        }
        // Protect both real faces when there are one or two remaining
        // intersections. A near-tangent view can cross either independently.
        for (ids, (gain, _)) in votes.groups {
            if ids.len() <= 2 {
                for id in ids {
                    *witnesses.entry(usize::from(id)).or_default() += gain;
                }
            }
        }
        let mut ranked = witnesses.into_iter().collect::<Vec<_>>();
        ranked.sort_unstable_by_key(|&(i, w)| (Reverse(w), i));
        let mut seen = fallback
            .chunks_exact(3)
            .map(|f| key(vertices, f))
            .collect::<BTreeSet<_>>();
        let mut used = extra.iter().flatten().copied().collect::<BTreeSet<_>>();
        for (i, _) in ranked {
            if *bytes < 12 || limit == 0 {
                break;
            }
            let root = owners[i];
            let face = &detail[3 * i..][..3];
            let new = face
                .iter()
                .filter(|&v| !packed.contains_key(v) && !used.contains(v))
                .count();
            let cost = 12 + new * stride;
            if cost > *bytes || allowances[root] < 3 || !seen.insert(key(vertices, face)) {
                continue;
            }
            extra[root].extend_from_slice(face);
            used.extend(face.iter().copied());
            *bytes -= cost;
            allowances[root] -= 3;
            limit -= 1;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::super::{Vec3, Votes};
    use super::*;

    #[derive(Clone, Copy)]
    struct Vertex(Vec3);
    impl Point for Vertex {
        fn position(&self) -> Vec3 {
            self.0
        }
    }
    // Two faces share one geometric edge across duplicated UV vertices.
    // The third face is another surface on the original line of sight.
    const POINTS: [Vertex; 7] = [
        Vertex(Vec3::ZERO),
        Vertex(Vec3::X),
        Vertex(Vec3::Y),
        Vertex(Vec3::X),
        Vertex(Vec3::ZERO),
        Vertex(Vec3::Z),
        Vertex(Vec3::ONE),
    ];
    const DETAIL: [u32; 9] = [0, 1, 2, 3, 4, 5, 2, 5, 6];

    fn choices(faces: &[u32], depth: u8, repeated: bool) -> Selection {
        let mut votes = Votes::default();
        votes.vote(&[0, 1, 2], 1 << 21, depth).unwrap();
        if repeated {
            votes.vote(&[0], 128, 2).unwrap()
        }
        Selection::new(votes, &POINTS, faces, &BTreeMap::new())
    }

    #[test]
    fn rare_edges_require_an_interior_observation_and_distinct_opposite_vertices() {
        let measure = |faces: &[u32], depth, repeated| {
            paired(&POINTS, faces, &choices(faces, depth, repeated))
        };
        assert_eq!(measure(&DETAIL, 2, false), BTreeSet::from([0, 1]));
        assert!(measure(&DETAIL, 1, false).is_empty());
        assert!(measure(&DETAIL, 2, true).is_empty());
        let mut duplicate = DETAIL;
        duplicate[5] = 2;
        assert!(measure(&duplicate, 2, false).is_empty());
        // An intermediate face cannot be admitted by the terminal pass.
        assert!(paired(&POINTS, &DETAIL[..3], &choices(&DETAIL, 2, false)).is_empty());
    }
    #[test]
    fn extra_faces_share_winding_vertex_and_branch_limits() {
        let selected = choices(&DETAIL, 2, false);
        let packed = (0..7).map(|v| (v, v)).collect::<BTreeMap<_, _>>();
        let test = |mut work, mut bytes, mut branches: [usize; 2], held: Vec<u32>| {
            let mut extra = [held, Vec::new()];
            Remainder {
                vertices: &POINTS,
                low: &[2, 5, 6].repeat(12),
                detail: &DETAIL,
                owners: &[0, 1, 1],
                packed: &packed,
            }
            .supplement(
                &selected,
                &mut extra,
                Limits {
                    indices: &mut branches,
                    bytes: &mut bytes,
                    stride: 32,
                    checks: &mut work,
                },
            );
            (extra, bytes, branches)
        };
        let (a, b) = (vec![0, 1, 2], vec![3, 4, 5]);
        assert_eq!(test(0, 24, [3, 3], vec![]), ([vec![], vec![]], 24, [3, 3]));
        assert_eq!(test(1, 11, [3, 3], vec![]), ([vec![], vec![]], 11, [3, 3]));
        assert_eq!(
            test(1, 24, [3, 3], vec![]),
            ([a.clone(), b.clone()], 0, [0, 0])
        );
        assert_eq!(
            test(1, 24, [0, 3], vec![]),
            ([vec![], b.clone()], 12, [0, 0])
        );
        assert_eq!(test(1, 24, [3, 3], a.clone()), ([a, b], 12, [3, 0]));
    }
}
