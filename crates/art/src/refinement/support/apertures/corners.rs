//! Predict difficult openings at repeated sharp corners from actual section hits.
//! This only changes how the cooker chooses between already exposed source faces.
//! The extra priority never introduces a new triangle or an unobserved face.

use super::{Vec3, Votes};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PAIRS: usize = 65_536;
const MAX_INCIDENT: usize = 64;
const MAX_COMPARISONS: usize = MAX_PAIRS * 4;

type Shape = ([u32; 3], [u32; 3], [u32; 9]);

/// A translation, reflection and triangle-order independent shape key. Include
/// both triangles and all distances between them. Edge lengths alone would
/// conflate the same corners folded at different angles.
fn shape(a: [Vec3; 3], b: [Vec3; 3], units: f64) -> Option<Shape> {
    let normal = |[o, x, y]: [Vec3; 3]| {
        let (u, v) = (x.as_dvec3() - o.as_dvec3(), y.as_dvec3() - o.as_dvec3());
        u.cross(v).try_normalize()
    };
    // A change of 60..120 degrees is sharp whichever winding is used.
    if normal(a)?.dot(normal(b)?).abs() > 0.5 {
        return None;
    }
    let length = |p: Vec3, q: Vec3| (p.as_dvec3().distance(q.as_dvec3()) * units).round() as u32;
    let side = |[o, x, y]: [Vec3; 3]| {
        let mut lengths = [length(o, x), length(x, y), length(y, o)];
        lengths.sort_unstable();
        lengths
    };
    let x = side(a);
    let y = side(b);
    if x[0] == 0 || y[0] == 0 {
        return None;
    }
    let mut spans = std::array::from_fn(|k| length(a[k / 3], b[k % 3]));
    spans.sort_unstable();
    Some((x.min(y), x.max(y), spans))
}

fn shared(a: [u32; 3], b: [u32; 3]) -> bool {
    a.iter().any(|v| b.contains(v))
}

/// A pair of faces must have a measured deep hole in a congruent corner,
/// and both faces here must also receive deep holes, independently. Require
/// a shared vertex absent from the parent. Large fans can be accidental
/// welds, so skip those. Abandon the optional pass on work or storage limits.
pub(super) fn add(
    votes: &mut Votes,
    points: &[Vec3],
    base: &[[u32; 3]],
    detail: &[[u32; 3]],
    checks: &mut usize,
) -> Option<bool> {
    let lo = points
        .iter()
        .copied()
        .fold(Vec3::splat(f32::MAX), Vec3::min);
    let hi = points
        .iter()
        .copied()
        .fold(Vec3::splat(-f32::MAX), Vec3::max);
    let width = (hi.as_dvec3() - lo.as_dvec3()).max_element();
    if !(width > 0.0 && width.is_finite()) {
        return None;
    }
    let units = 65_536.0 / width;
    let corners = |id: u16| detail[id as usize].map(|v| points[v as usize]);
    let mut exposed = vec![false; detail.len()];
    let mut known = BTreeMap::new();
    let mut tests = MAX_COMPARISONS;
    let mut test = || {
        tests = tests.checked_sub(1)?;
        *checks = checks.checked_sub(1)?;
        Some(())
    };
    for (ids, &(_, depth)) in &votes.groups {
        if depth != 2 {
            continue;
        }
        for &id in ids {
            exposed[id as usize] = true;
        }
        if let [a, b] = ids[..] {
            test()?;
            if shared(detail[a as usize], detail[b as usize]) {
                if let Some(key) = shape(corners(a), corners(b), units) {
                    known.entry(key).or_insert([a, b]);
                    if known.len() > MAX_PAIRS {
                        return None;
                    }
                }
            }
        }
    }
    if known.is_empty() {
        return Some(false);
    }
    let mut present = vec![false; points.len()];
    for &v in base.iter().flatten() {
        present[v as usize] = true;
    }
    let mut stars = vec![Vec::<u16>::new(); points.len()];
    for (id, face) in detail.iter().enumerate() {
        if exposed[id] {
            for &v in face {
                if !present[v as usize] {
                    stars[v as usize].push(id as u16);
                }
            }
        }
    }

    let mut extra = BTreeSet::new();
    for star in stars {
        if star.len() > MAX_INCIDENT {
            continue;
        }
        for (i, &a) in star.iter().enumerate() {
            for &b in &star[i + 1..] {
                test()?;
                if votes.groups.get(&[a, b][..]).is_some_and(|s| s.1 == 2) {
                    continue;
                }
                let Some(key) = shape(corners(a), corners(b), units) else {
                    continue;
                };
                let Some(source) = known.get(&key) else {
                    continue;
                };
                if source.iter().any(|&s| {
                    [a, b]
                        .iter()
                        .any(|&t| shared(detail[s as usize], detail[t as usize]))
                }) {
                    continue;
                }
                extra.insert([a, b]);
                if extra.len() > MAX_PAIRS {
                    return None;
                }
            }
        }
    }
    if extra.len() * 2 > votes.remaining {
        return None;
    }
    let expanded = !extra.is_empty();
    // One small premium per predicted pair. A real deep hit always has
    // 32 times this priority. Preserve direct vote counts and margins.
    for ids in extra {
        votes.vote(&ids, 4096, 0)?;
    }
    Some(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Vec<Vec3>, [[u32; 3]; 4], Votes) {
        let mut p = vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
        let offset = Vec3::new(3., 2., 1.);
        p.extend([offset, offset - Vec3::Y, offset + Vec3::Z, offset + Vec3::X]);
        let faces = [[0, 1, 2], [1, 0, 3], [4, 6, 5], [4, 5, 7]];
        let mut votes = Votes::default();
        for ids in [[0, 1], [0, 2], [1, 3]] {
            votes.vote(&ids, 128, 2).unwrap();
        }
        (p, faces, votes)
    }

    #[test]
    fn infer_only_a_separate_exposed_copy_of_the_same_fold() {
        let (p, faces, mut votes) = pair();
        let mut budget = 100;
        assert_eq!(add(&mut votes, &p, &[], &faces, &mut budget), Some(true));
        assert!(budget < 100);
        assert_eq!(votes.groups.get(&[2, 3][..]), Some(&(4096, 0)));
        assert_eq!(votes.groups.get(&[0, 1][..]), Some(&(128, 2)));
        assert_eq!(votes.groups.len(), 4);
        assert_eq!(votes.remaining, super::super::MAX_REFERENCES - 8);
    }

    #[test]
    fn skip_unexposed_flat_present_and_already_observed_pairs() {
        for k in 0..6 {
            let (mut p, faces, mut votes) = pair();
            let mut base = Vec::new();
            match k {
                0 => {
                    votes.groups.remove(&[1, 3][..]);
                }
                1 => p[7] = p[4] - Vec3::Z, // coplanar plates
                2 => base.push([4, 5, 0]),  // complete hinge already in the ordinary parent
                3 => votes.vote(&[2, 3], 128, 2).unwrap(),
                4 => p[7] += Vec3::X * 0.015,
                _ => p[7] = p[4],
            }
            let old = votes.groups.clone();
            assert_eq!(add(&mut votes, &p, &base, &faces, &mut 100), Some(false));
            assert_eq!(votes.groups, old);
        }
    }

    #[test]
    fn matching_uses_joint_distances_and_ignores_winding() {
        let x = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let y = [Vec3::ZERO, Vec3::X, Vec3::Z];
        let y2 = [Vec3::ZERO, Vec3::X, Vec3::new(0., 0.28, 0.96)];
        let a = shape(x, y, 10_000.).unwrap();
        let b = shape(x, y2, 10_000.).unwrap();
        assert_eq!(a.0, b.0);
        assert_eq!(a.1, b.1);
        assert_ne!(a.2, b.2);
        let mut flip = x;
        flip.swap(0, 1);
        assert_eq!(shape(y, flip, 10_000.), Some(a));
    }

    #[test]
    fn abort_without_partial_votes_on_either_quota() {
        let (p, faces, mut votes) = pair();
        let old = votes.groups.clone();
        assert_eq!(add(&mut votes, &p, &[], &faces, &mut 0), None);
        assert_eq!(votes.groups, old);
        votes.remaining = 1;
        assert_eq!(add(&mut votes, &p, &[], &faces, &mut 100), None);
        assert_eq!(votes.groups, old);
        assert_eq!(votes.remaining, 1);
    }
}
