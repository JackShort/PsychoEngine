//! Recover silhouettes from a bounded sample of model-local sections. A ray
//! can cross several disjoint surfaces. Keep all original faces it encounters
//! as alternatives until deciding which root contributes each witness.
use super::Point;
use crate::{Vec2, Vec3, vec3};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

mod corners;
mod residual;
pub(super) use residual::Remainder;
mod sections;
use sections::{Scan, Surface};

const MAX_STACKS: usize = 2048;
const DIRECTIONS: usize = 48;
// Number of stored u16 face IDs across all worker maps.
// Merging consumes the maps in lane order.
const MAX_REFERENCES: usize = 3 * 640 * 1024;

struct Votes {
    groups: BTreeMap<Vec<u16>, (u64, u8)>,
    remaining: usize,
}

impl Default for Votes {
    fn default() -> Self {
        Self {
            groups: BTreeMap::new(),
            remaining: MAX_REFERENCES,
        }
    }
}

impl Votes {
    #[cfg(test)]
    fn record(&mut self, faces: &[u16], weight: u64) -> Option<()> {
        self.vote(faces, weight, 0)
    }

    fn vote(&mut self, faces: &[u16], weight: u64, margin: u8) -> Option<()> {
        if let Some((n, needed)) = self.groups.get_mut(faces) {
            *n = n.saturating_add(weight);
            *needed = (*needed).max(margin);
        } else {
            self.remaining = self.remaining.checked_sub(faces.len())?;
            self.groups.insert(faces.to_vec(), (weight, margin));
        }
        Some(())
    }
}

pub(super) struct Limits<'a> {
    pub indices: &'a mut [usize],
    pub bytes: &'a mut usize,
    pub stride: usize,
    pub checks: &'a mut usize,
}

// Greedy weighted set cover. A heap entry bounds the current score
// until popped. A group contributes once, whoever wins it first. A
// rejected candidate leaves all its alternatives available. After the
// initial pass, one-for-one exchanges may improve the chosen cover.
pub(super) struct Selection {
    mean_area: f32,
    queue: BinaryHeap<(u64, usize, u32, Reverse<usize>)>,
    // Unchosen face: marginal gain. Chosen face: loss on removal.
    current: Vec<u64>,
    incident: Vec<Vec<usize>>,
    // Number and XOR of winners per group. A count of one identifies
    // the sole winner without rescanning all the alternatives.
    hits: Vec<(usize, usize)>,
    active: Vec<bool>,
    groups: Vec<(Vec<u16>, u64)>,
    interior: Vec<bool>,
}

// A ray close to a seam can have several alternatives. Larger source
// faces tend to survive a small change in viewing direction. Bound the
// initial preference to 3x and normalize by the mean so model units do
// not affect it. Exchanges still optimize the original coverage votes.
fn rank(score: u64, area_squared: u32, mean: f32) -> u64 {
    let area = f32::from_bits(area_squared).sqrt();
    let bonus = if mean > 0.0 && mean.is_finite() {
        (512.0 * area / (mean + area)) as u64
    } else {
        0
    };
    score.saturating_mul(256 + bonus.min(512))
}

// A ray through the two sides of a sharp crease can disappear with
// a tiny change in direction. The fold angle is measured about the
// shared geometric edge, even when a UV seam duplicates its vertices.
// A flat edge has opposite side vectors. At a fold sharper than a
// right angle, both side vectors point into the same half-space.
fn folded_pair<T: Point>(faces: &[u16], vertices: &[T], detail: &[u32]) -> bool {
    let [a, b] = faces else { return false };
    let triangle = |id: u16| {
        let start = 3 * usize::from(id);
        [0, 1, 2].map(|k| vertices[detail[start + k] as usize].position())
    };
    let a = triangle(*a);
    let b = triangle(*b);
    for i in 0..3 {
        let p = a[i];
        let q = a[(i + 1) % 3];
        if b.contains(&p) && b.contains(&q) {
            let Some(&r) = b.iter().find(|&&v| v != p && v != q) else {
                return false;
            };
            if r == a[(i + 2) % 3] {
                // A duplicated two-sided polygon occupies no fold.
                return false;
            }
            let edge = q - p;
            return edge.cross(a[(i + 2) % 3] - p).dot(edge.cross(r - p)) > 0.;
        }
    }
    false
}

impl Selection {
    fn new<T: Point>(
        votes: Votes,
        vertices: &[T],
        detail: &[u32],
        packed: &crate::refinement::Places,
    ) -> Self {
        let count = detail.len() / 3;
        let mut current = vec![0u64; count];
        let mut incident = vec![vec![]; count];
        let mut groups = Vec::with_capacity(votes.groups.len());
        let mut interior = Vec::with_capacity(votes.groups.len());
        for (faces, (weight, margin)) in votes.groups {
            interior.push(margin == 2);
            // A narrow aperture may yield one subpixel on one projection.
            // Pay a one-time premium for *each distinct* set of covering
            // triangles. Repeated wide hits keep only their ordinary weight.
            let weight = weight
                + match margin {
                    2 => 1024 * 128,
                    1 if folded_pair(&faces, vertices, detail) => 1024 * 4,
                    _ => 0,
                };
            for &face in &faces {
                current[face as usize] += weight;
                incident[face as usize].push(groups.len());
            }
            groups.push((faces, weight));
        }
        let mut candidates = Vec::new();
        let mut sum = 0.0f32;
        for (i, &score) in current.iter().enumerate() {
            if score == 0 {
                continue;
            }
            let ids = &detail[3 * i..][..3];
            let shared = ids.iter().filter(|v| packed.contains_key(v)).count();
            let [a, b, c] = [ids[0], ids[1], ids[2]].map(|v| vertices[v as usize].position());
            // Break equal scores by vertex reuse, then area, then stable ID.
            // For nonnegative floats the bit pattern preserves numeric order.
            let area = (b - a).cross(c - a).length_squared();
            sum += area.sqrt();
            candidates.push((score, shared, area.to_bits(), Reverse(i)));
        }
        let mean_area = sum / candidates.len().max(1) as f32;
        for (score, _, area, _) in &mut candidates {
            *score = rank(*score, *area, mean_area);
        }
        Self {
            mean_area,
            queue: BinaryHeap::from(candidates),
            hits: vec![(0, 0); groups.len()],
            active: vec![false; count],
            current,
            incident,
            groups,
            interior,
        }
    }

    pub(super) fn next(&mut self) -> Option<usize> {
        while let Some((prior, shared, area, Reverse(i))) = self.queue.pop() {
            let score = rank(self.current[i], area, self.mean_area);
            if score == prior {
                return Some(i);
            }
            if score != 0 {
                self.queue.push((score, shared, area, Reverse(i)))
            }
        }
        None
    }

    fn change(&mut self, i: usize, adding: bool) {
        debug_assert_ne!(adding, self.active[i]);
        self.active[i] = adding;
        for &index in &self.incident[i] {
            let (faces, weight) = &self.groups[index];
            let (count, owner) = &mut self.hits[index];
            if *count == 0 {
                for &face in faces {
                    self.current[face as usize] -= *weight;
                }
            } else if *count == 1 {
                self.current[*owner] -= *weight;
            }
            *owner ^= i;
            if adding {
                *count += 1;
            } else {
                *count -= 1;
            }
            if *count == 0 {
                for &face in faces {
                    self.current[face as usize] += *weight;
                }
            } else if *count == 1 {
                self.current[*owner] += *weight;
            }
        }
    }

    pub(super) fn cover(&mut self, i: usize) {
        self.change(i, true);
    }

    pub(super) fn improve(
        &mut self,
        detail: &[u32],
        assignments: &[usize],
        allowed: &[usize],
        packed: &crate::refinement::Places,
        limits: Limits<'_>,
    ) {
        // One ordinary exact interior vote has weight 128. Prefer
        // retaining one existing vertex over two votes. Every accepted
        // exchange must *also* improve coverage without this preference.
        const REUSE: i64 = 128 * 2;
        let Limits {
            indices: room,
            bytes,
            stride,
            checks,
        } = limits;
        if *checks == 0 || allowed.is_empty() {
            return;
        }
        // Dense IDs in *source index* space. Coincident positions at a UV or
        // material seam still consume distinct vertex records.
        let mut map = BTreeMap::new();
        let mut usage = Vec::new();
        let mut vertex = vec![[0; 3]; self.current.len()];
        for &i in allowed {
            let f = &detail[3 * i..];
            vertex[i] = [f[0], f[1], f[2]].map(|k| {
                let id = *map.entry(k).or_insert_with(|| {
                    usage.push(usize::from(packed.contains_key(&k)));
                    usage.len() - 1
                });
                usage[id] += usize::from(self.active[i]);
                id
            });
        }
        let all = room.len();
        let mut costs = vec![Vec::new(); (all + 1) * 4];
        let mut overlap = vec![0u64; self.current.len()];
        let mut touched = Vec::new();
        let mut spend = |n| {
            if *checks < n {
                *checks = 0;
                return false;
            }
            *checks -= n;
            true
        };
        for _ in 0..128 {
            if !spend(allowed.len() + room.len()) {
                return;
            }
            for row in &mut costs {
                row.clear()
            }
            for &i in allowed {
                if self.active[i] {
                    let savings = vertex[i].iter().filter(|&&v| usage[v] == 1).count() as i64;
                    let pair = (self.current[i] as i64 - savings * REUSE, i);
                    // A nearly full byte budget can exclude many faces.
                    // Bucket by the minimum number of releasable records.
                    for needed in 0..=savings as usize {
                        costs[4 * all + needed].push(pair);
                        if room[assignments[i]] < 3 {
                            costs[4 * assignments[i] + needed].push(pair);
                        }
                    }
                }
            }
            for row in &mut costs {
                row.sort_unstable()
            }
            let mut winner = (0i64, 0, 0);
            for &i in allowed {
                let gain = self.current[i] as i64;
                if self.active[i] || gain + 3 * REUSE <= winner.0 {
                    continue;
                }
                let incoming = vertex[i];
                let extra = incoming.iter().filter(|&&v| usage[v] == 0).count();
                let score = |j: usize, retained: u64| {
                    let removed = vertex[j]
                        .iter()
                        .filter(|&&v| usage[v] == 1 && !incoming.contains(&v))
                        .count();
                    let improvement = gain - (self.current[j] - retained) as i64;
                    if improvement <= 0 || stride * extra > *bytes + stride * removed {
                        return 0;
                    }
                    improvement + REUSE * (removed as i64 - extra as i64)
                };
                let root = assignments[i];
                let pool = if room[root] < 3 { root } else { all };
                // Compare independent removals in increasing order of
                // optimistic loss. A non-overlapping pair can't beat
                // gain minus that loss. Index costs always cancel.
                let needed = extra.saturating_sub(*bytes / stride.max(1));
                for &(loss, j) in &costs[4 * pool + needed] {
                    if gain <= loss + winner.0 {
                        break;
                    }
                    if !spend(1) {
                        return;
                    }
                    let value = score(j, 0);
                    if value > winner.0 {
                        winner = (value, i, j);
                    }
                }
                // A shared vote with exactly one incumbent isn't lost when
                // the new face covers it. Credit it to that pair alone.
                if !spend(self.incident[i].len()) {
                    return;
                }
                for &g in &self.incident[i] {
                    let (hits, j) = self.hits[g];
                    if hits != 1 || pool != all && assignments[j] != root {
                        continue;
                    }
                    if overlap[j] == 0 {
                        touched.push(j);
                    }
                    overlap[j] += self.groups[g].1;
                }
                for j in touched.drain(..) {
                    let retained = std::mem::take(&mut overlap[j]);
                    let value = score(j, retained);
                    if value > winner.0 {
                        winner = (value, i, j);
                    }
                }
            }
            // Commit only complete exchanges. A spent work budget
            // leaves the previous valid choice and byte balance intact.
            let (gain, i, j) = winner;
            if gain == 0 {
                break;
            }
            self.change(j, false);
            self.change(i, true);
            room[assignments[j]] += 3;
            room[assignments[i]] -= 3;
            for v in vertex[j] {
                usage[v] -= 1;
                if usage[v] == 0 {
                    *bytes += stride;
                }
            }
            for v in vertex[i] {
                if usage[v] == 0 {
                    *bytes -= stride;
                }
                usage[v] += 1;
            }
        }
    }

    pub(super) fn eligible(&self, i: usize) -> bool {
        !self.incident[i].is_empty()
    }

    pub(super) fn selected(&self, i: usize) -> bool {
        self.active[i]
    }
}

// The lane count and pass assignment depend only on the input. Neither
// scheduling nor thread availability changes a quota or winning triangle.
// Tiny jobs stay on one lane. At most two additional host threads are used.
fn survey(
    points: &[Vec3],
    low: &[[u32; 3]],
    high: &[[u32; 3]],
    budget: &mut usize,
    workers: usize,
    residual: bool,
) -> Option<Votes> {
    let stacks = high.len().div_ceil(8).clamp(32, MAX_STACKS);
    let lanes = if high.len() >= 4096 && *budget >= 1_000_000 {
        3
    } else {
        1
    };
    let quota = *budget / lanes;
    let base = Surface::new(low);
    let detail = Surface::new(high);
    let run = |lane: usize| {
        let mut scan = Scan::new();
        let mut left = quota;
        let mut votes = Votes {
            remaining: MAX_REFERENCES / lanes,
            ..Votes::default()
        };
        let start = if residual { MAX_STACKS } else { 0 };
        'stacks: for pass in (1 + lane + start..=stacks + start).step_by(lanes) {
            if scan
                .slice(points, &base, &detail, pass, &mut left)
                .is_none()
            {
                break;
            }
            // Project a stack along successive directions in its plane.
            // Half a turn covers a full set of lines. The cubic term puts
            // extra samples near ground-level views, where gaps between
            // shells often persist. The linear term retains steep views.
            let offset = (pass as f64 * 0.274_917_217_635_4).fract();
            for n in 0..DIRECTIONS {
                let q = (n as f64 + offset) * 2. / DIRECTIONS as f64 - 1.;
                let theta = std::f64::consts::FRAC_PI_2 * (1. + 0.08 * q + 0.92 * q.powi(3));
                let (sin, cos) = theta.sin_cos();
                let axis = Vec2::new(cos as f32, sin as f32);

                // Most views require two rows of fine coverage in each
                // direction. Periodically sample a narrower margin and the
                // outside edge. De-correlate the choice from azimuth and lane.
                let bucket = ((pass * DIRECTIONS + n) as u32).wrapping_mul(0x9e37_79b9) >> 16;
                let margin = if residual {
                    2
                } else if bucket % 128 == 0 {
                    0
                } else if bucket % 8 == 0 {
                    1
                } else {
                    2
                };
                if scan.project(axis, margin, &mut left).is_none() {
                    break 'stacks;
                }
                if scan.collect(&mut votes).is_none() {
                    // Projection finished. Each vote describes a complete
                    // covering set. Preserve the sets already admitted if
                    // the next one would exhaust this lane's storage.
                    break 'stacks;
                }
            }
        }
        (quota - left, votes)
    };
    if lanes == 1 {
        let (spent, votes) = run(0);
        *budget -= spent;
        return Some(votes);
    }
    let rows = std::thread::scope(|scope| {
        let tasks = (1..lanes)
            .map(|lane| {
                let task = if lane < workers {
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || run(lane))
                        .ok()
                } else {
                    None
                };
                (lane, task)
            })
            .collect::<Vec<_>>();
        let mut rows = vec![run(0)];
        for (lane, task) in tasks {
            rows.push(match task {
                Some(handle) => handle.join().expect("coverage worker"),
                None => run(lane),
            })
        }
        rows
    });
    *budget -= rows.iter().map(|(spent, _)| spent).sum::<usize>();
    let mut votes = Votes::default();
    for (_, row) in rows {
        for (faces, (weight, margin)) in row.groups {
            votes.vote(&faces, weight, margin)?;
        }
    }
    Some(votes)
}

struct Meshes {
    points: Vec<Vec3>,
    low: Vec<[u32; 3]>,
    high: Vec<[u32; 3]>,
}

fn normalize<T: Point>(vertices: &[T], base: &[u32], detail: &[u32]) -> Option<Meshes> {
    // Join coincident edge endpoints in the section graph, including across
    // UV seams. Voting and packing still use the original face IDs.
    if detail.len() / 3 > usize::from(u16::MAX) + 1 {
        return None;
    }
    let mut compact = BTreeMap::new();
    let mut points = vec![];
    let mut reduce = |indices: &[u32]| {
        indices
            .chunks_exact(3)
            .map(|ids| {
                [ids[0], ids[1], ids[2]].map(|id| {
                    let position = vertices[id as usize].position();
                    *compact
                        .entry(position.to_array().map(f32::to_bits))
                        .or_insert_with(|| {
                            let index = points.len() as u32;
                            points.push(position);
                            index
                        })
                })
            })
            .collect::<Vec<_>>()
    };
    let high = reduce(detail);
    let low = reduce(base);
    if points.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let min = points
        .iter()
        .copied()
        .fold(Vec3::splat(f32::MAX), Vec3::min);
    let max = points
        .iter()
        .copied()
        .fold(Vec3::splat(-f32::MAX), Vec3::max);
    let center = (min + max) * 0.5;
    let radius = points
        .iter()
        .map(|p| p.distance_squared(center))
        .fold(0.0_f32, f32::max)
        .sqrt();
    if !radius.is_finite() || radius < 1e-5 {
        return None;
    }
    for p in &mut points {
        *p = (*p - center) / radius;
    }
    Some(Meshes { points, low, high })
}

pub(super) fn sample<T: Point>(
    vertices: &[T],
    base: &[u32],
    detail: &[u32],
    packed: &crate::refinement::Places,
    budget: &mut usize,
    checks: Option<&mut usize>,
) -> Option<(Selection, bool)> {
    let Meshes { points, low, high } = normalize(vertices, base, detail)?;
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let mut votes = survey(&points, &low, &high, budget, workers, false)?;
    if votes.groups.is_empty() {
        return None;
    }
    let repeated = checks
        .and_then(|limit| corners::add(&mut votes, &points, &low, &high, limit))
        .unwrap_or(false);
    Some((Selection::new(votes, vertices, detail, packed), repeated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Vertex(Vec3);
    impl Point for Vertex {
        fn position(&self) -> Vec3 {
            self.0
        }
    }

    #[test]
    fn a_sharp_fold_needs_an_edge_and_survives_uv_seams_and_flipped_winding() {
        let v = [
            Vertex(Vec3::ZERO),
            Vertex(Vec3::X),
            Vertex(Vec3::Y),
            Vertex(Vec3::ZERO),
            Vertex(Vec3::X),
            Vertex(Vec3::Y + Vec3::Z),
            Vertex(-Vec3::Y),
            Vertex(Vec3::Z),
        ];
        let indices = [
            0, 1, 2, // reference
            3, 4, 5, // acute, separate seam vertices
            4, 3, 5, // same geometry in reverse order
            4, 3, 6, // coplanar
            4, 3, 7, // right angle
            3, 6, 5, // shared vertex only
        ];
        for second in 1..=5 {
            assert_eq!(folded_pair(&[0, second], &v, &indices), second <= 2);
            assert_eq!(folded_pair(&[second, 0], &v, &indices), second <= 2);
        }
        assert!(!folded_pair(&[0], &v, &indices));
        assert!(!folded_pair(&[0, 1, 2], &v, &indices));
        assert!(!folded_pair(&[0, 0], &v, &indices));
    }

    #[test]
    fn seam_preference_is_bounded_and_independent_of_units() {
        let s = |a: f32, mean: f32| rank(10, (a * a).to_bits(), mean);
        assert_eq!(s(1., 1.), 5120);
        assert_eq!(s(1., 4.), s(32., 128.));
        assert_eq!(s(1., 0.), 2560);
        assert_eq!(s(0., 1.), 2560);
        assert!(s(1., 2.) < s(2., 2.));
        assert!(s(1000000., 1.) <= 7680);
        assert_eq!(rank(0, 1.0f32.to_bits(), 1.), 0);
    }

    #[test]
    fn a_saturated_owner_does_not_take_away_other_witnesses() {
        let vertices = [
            Vertex(Vec3::ZERO),
            Vertex(Vec3::X),
            Vertex(Vec3::Y),
            Vertex(Vec3::Z),
            Vertex(Vec3::ONE),
        ];
        let triangles = [0, 1, 2, 0, 2, 3, 1, 3, 4];
        let choose = || {
            let mut votes = Votes::default();
            votes.record(&[0, 1], 8).unwrap();
            votes.record(&[2], 5).unwrap();
            // Give the first face a tie advantage through vertex reuse.
            Selection::new(votes, &vertices, &triangles, &[(1, 0)].into_iter().collect())
        };
        let mut selected = choose();
        assert_eq!(selected.next(), Some(0));
        selected.cover(0);
        assert_eq!(selected.next(), Some(2));
        assert_eq!(selected.next(), None);
        let mut skipped = choose();
        assert_eq!(skipped.next(), Some(0));
        assert_eq!(skipped.next(), Some(1));
        skipped.cover(1);
        assert_eq!(skipped.next(), Some(2));
    }
    #[test]
    fn incomplete_views_and_oversized_inputs_cannot_create_candidates() {
        let p = [Vertex(Vec3::ZERO), Vertex(Vec3::X), Vertex(Vec3::Y)];
        let mut budget = 1;
        let cache = Default::default();
        assert!(
            sample(
                &p,
                &[0, 1, 2],
                &[0, 1, 2],
                &cache,
                &mut budget,
                Some(&mut 2)
            )
            .is_none()
        );
        let oversized = vec![0; 3 * 65537];
        assert!(
            sample(
                &p,
                &[0, 1, 2],
                &oversized,
                &cache,
                &mut budget,
                Some(&mut 2)
            )
            .is_none()
        );
        let mut votes = Votes {
            remaining: 0,
            ..Votes::default()
        };
        assert!(votes.record(&[0], 1).is_none());
        assert!(votes.groups.is_empty());
    }

    #[test]
    fn worker_count_and_quota_exhaustion_preserve_exact_votes() {
        let points = [
            vec3(-0.63, -0.61, 0.),
            vec3(0.64, -0.61, 0.),
            vec3(0.03, 0.65, 0.),
        ];
        // Padded to exercise the parallel path with a small deterministic
        // shape. Only the first source face contributes area.
        let mut faces = vec![[0, 0, 0]; 4096];
        faces[0] = [0, 1, 2];
        let run = |workers| {
            let mut budget = 1_000_000;
            let votes = survey(&points, &[], &faces, &mut budget, workers, false).unwrap();
            assert!(budget < 1_000_000);
            assert!(votes.groups.contains_key(&vec![0]));
            (budget, votes.groups)
        };
        assert_eq!(run(1), run(3));
    }
    #[test]
    fn exchanges_credit_overlap_and_preserve_both_byte_and_branch_budgets() {
        let points = [Vertex(Vec3::ZERO), Vertex(Vec3::X), Vertex(Vec3::Y)].repeat(3);
        let faces = [0, 1, 2, 3, 4, 5, 6, 7, 8];
        let stride = std::mem::size_of::<Vertex>();
        let trial = |assign: [usize; 3],
                     packed: crate::refinement::Places,
                     mut room: [usize; 3],
                     mut bytes: usize| {
            let mut visits = 10_000;
            let mut votes = Votes::default();
            for (ids, w) in [
                (&[0u16, 1][..], 18),
                (&[0u16, 2][..], 19),
                (&[1u16][..], 10),
                (&[2u16][..], 11),
            ] {
                votes.record(ids, w * 65536).unwrap();
            }
            let mut s = Selection::new(votes, &points, &faces, &packed);
            assert_eq!(s.next(), Some(0));
            s.cover(0);
            assert_eq!(s.next(), Some(2));
            s.cover(2);
            // Face 1 gains only ten points. Dropping face 0 costs
            // eighteen unless the overlapping [0,1] group survives.
            assert_eq!(s.current, [18 * 65536, 10 * 65536, 11 * 65536]);
            s.improve(
                &faces,
                &assign,
                &[0, 1, 2],
                &packed,
                Limits {
                    indices: &mut room,
                    bytes: &mut bytes,
                    stride,
                    checks: &mut visits,
                },
            );
            assert!(visits < 10_000);
            (s, bytes, room)
        };

        let (mut s, bytes, room) = trial([0, 0, 2], Default::default(), [0; 3], 0);
        assert_eq!((bytes, room), (0, [0; 3]));
        assert_eq!(s.active, [false, true, true]);
        assert_eq!(s.current, [0, 28 * 65536, 30 * 65536]);
        // If the shared work quota ends mid-scan, do not commit a
        // partially compared pair or change ownership.
        let mut tiny = 1;
        let mut spare = [0, 0, 0];
        let mut available = 0;
        s.improve(
            &faces,
            &[0, 0, 2],
            &[0, 1, 2],
            &Default::default(),
            Limits {
                indices: &mut spare,
                bytes: &mut available,
                stride,
                checks: &mut tiny,
            },
        );
        assert_eq!((tiny, available, spare), (0, 0, [0; 3]));
        assert_eq!(s.active, [false, true, true]);
        s.change(1, false);
        s.change(0, true);
        assert_eq!(s.current, [18 * 65536, 10 * 65536, 11 * 65536]);

        let (s, _, _) = trial([0, 1, 2], Default::default(), [0; 3], 0);
        assert_eq!(s.active, [true, false, true]);
        let packed: crate::refinement::Places = [(0, 0), (1, 1), (2, 2)].into_iter().collect();
        let (s, _, _) = trial([0, 1, 2], packed.clone(), [0, 3, 0], 3 * stride - 1);
        assert_eq!(s.active, [true, false, true]);
        let (s, bytes, room) = trial([0, 1, 2], packed, [0, 3, 0], 3 * stride);
        assert_eq!(s.active, [false, true, true]);
        assert_eq!((bytes, room), (0, [3, 0, 0]));
    }
}
