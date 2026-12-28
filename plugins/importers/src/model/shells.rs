//! A coarse mesh for models of many loose shells: planks, boxes, bolts. Each
//! shell needs a few triangles whatever its size, so edges alone cannot bring
//! such a model under its budget. Small shells go whole here, the smallest
//! first, and the others keep their form.
use super::RawPiece;
use glam::Vec3;
use std::collections::HashMap;

/// Shells smaller than this share of the piece are two or three pixels wide
/// at the size on the screen where a coarse mesh takes over.
const SMALL: f32 = 0.02;
/// How far what stays may be off, as a share of the piece.
const OFF: f32 = 0.02;
/// A mesh that is further off than this may have lost sides of its shells.
pub(super) const TORN: f32 = 0.03;
/// Share of the surface that may go to meet the budget, and the most that one
/// shell of it may have.
const LOSE: [f64; 2] = [0.04, 0.003];
/// A mesh of up to so many times the budget is better than a torn one, and so
/// is any with no more than this many indices.
const OVER: usize = 4;
const LITTLE: usize = 6000;

struct Shell {
    area: f64,
    size: f32,
    /// Triangles, by their number.
    own: Vec<u32>,
}
/// Triangles that hang together, wherever their vertices are split.
fn split(points: &[Vec3], indices: &[u32]) -> Vec<Shell> {
    let mut first = HashMap::new();
    let mut top: Vec<u32> = points.iter().enumerate().map(|(i, p)| *first.entry(p.to_array().map(|x| (x + 0.).to_bits())).or_insert(i as u32)).collect();
    fn find(top: &mut [u32], mut v: u32) -> u32 {
        while top[v as usize] != v {
            top[v as usize] = top[top[v as usize] as usize];
            v = top[v as usize];
        }
        v
    }
    for t in indices.chunks_exact(3) {
        for k in [1, 2] {
            let (a, b) = (find(&mut top, t[0]), find(&mut top, t[k]));
            // The smaller number leads, so the order of triangles is no matter.
            top[a.max(b) as usize] = a.min(b);
        }
    }
    let mut place = HashMap::new();
    let mut out: Vec<(Shell, Vec3, Vec3)> = vec![];
    for (i, t) in indices.chunks_exact(3).enumerate() {
        let k = *place.entry(find(&mut top, t[0])).or_insert_with(|| {
            out.push((Shell { area: 0., size: 0., own: vec![] }, Vec3::INFINITY, Vec3::NEG_INFINITY));
            out.len() - 1
        });
        let [a, b, c] = [t[0], t[1], t[2]].map(|v| points[v as usize]);
        let (shell, lo, hi) = &mut out[k];
        shell.area += f64::from((b - a).cross(c - a).length());
        shell.own.push(i as u32);
        (*lo, *hi) = (lo.min(a).min(b).min(c), hi.max(a).max(b).max(c));
    }
    out.into_iter().map(|(s, lo, hi)| Shell { size: (hi - lo).length(), ..s }).collect()
}
fn gather(shells: &[&Shell], indices: &[u32]) -> Vec<u32> {
    let mut all: Vec<u32> = shells.iter().flat_map(|s| &s.own).copied().collect();
    all.sort_unstable();
    all.iter().flat_map(|&t| &indices[t as usize * 3..][..3]).copied().collect()
}

/// The piece with at most `max` indices, or more where its shells cannot do
/// with fewer. None if that is still not enough, or if the
/// piece is one shell. `reduce` takes edges away from the triangles it gets,
/// down to `max` indices but no further off than a share of the piece.
pub(super) fn keep(piece: &RawPiece, max: usize, reduce: impl Fn(&[u32], f32) -> Vec<u32>) -> Option<Vec<u32>> {
    let points: Vec<Vec3> = piece.vertices.iter().map(|v| Vec3::from(v.pos)).collect();
    let shells = split(&points, &piece.indices);
    if shells.len() < 2 {
        return None;
    }
    let (lo, hi) = piece.indices.iter().map(|&i| points[i as usize]).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(p), b.max(p)));
    let size = (hi - lo).length();
    let large: Vec<&Shell> = shells.iter().filter(|s| s.size >= size * SMALL).collect();
    if large.is_empty() {
        return None;
    }
    let out = reduce(&gather(&large, &piece.indices), OFF);
    if out.is_empty() {
        return None;
    }
    // Whatever is still too much goes by area.
    let mut left = split(&points, &out);
    left.sort_by(|a, b| b.area.total_cmp(&a.area));
    let whole: f64 = left.iter().map(|s| s.area).sum();
    let (mut lost, mut count) = (0., out.len());
    while count > max && let Some(s) = left.last().filter(|s| lost + s.area <= whole * LOSE[0] && s.area <= whole * LOSE[1]) {
        lost += s.area;
        count -= s.own.len() * 3;
        left.pop();
    }
    (count > 0 && count <= max.saturating_mul(OVER).max(LITTLE)).then(|| gather(&left.iter().collect::<Vec<_>>(), &out))
}

#[cfg(test)]
mod tests {
    use super::super::{ModelVertex, reduce};
    use super::*;
    use glam::Vec2;

    /// A plank along X with its long edges cut off. Every side has vertices of
    /// its own.
    fn plank(piece: &mut RawPiece, at: Vec3, size: Vec3) {
        let cut = size.y.min(size.z) * 0.2;
        let (y, z) = (size.y / 2., size.z / 2.);
        let round = [(-y, cut - z), (-y, z - cut), (cut - y, z), (y - cut, z), (y, z - cut), (y, cut - z), (y - cut, -z), (cut - y, -z)];
        let mut face = |corners: &[Vec3]| {
            let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize();
            let start = piece.vertices.len() as u32;
            piece.vertices.extend(corners.iter().map(|&p| ModelVertex::new(at + p, normal, Vec2::new(p.x, p.y + p.z))));
            piece.indices.extend((2..corners.len() as u32).flat_map(|k| [start, start + k - 1, start + k]));
        };
        let end = |x: f32| round.map(|(y, z)| Vec3::new(x, y, z));
        let (left, right) = (end(-size.x / 2.), end(size.x / 2.));
        for k in 0..8 {
            let n = (k + 1) % 8;
            face(&[left[k], left[n], right[n], right[k]]);
        }
        face(&right);
        face(&[7, 6, 5, 4, 3, 2, 1, 0].map(|k| left[k]));
    }

    /// A crate of planks and nails.
    fn stack() -> (RawPiece, Vec<(Vec3, Vec3)>) {
        let mut out = RawPiece::default();
        let mut planks = vec![];
        for y in 0..5 {
            for z in 0..6 {
                planks.push((Vec3::new(0., y as f32 * 0.2, z as f32 * 0.18), Vec3::new(1.2, 0.03, 0.15)));
            }
        }
        for &(at, size) in &planks {
            plank(&mut out, at, size);
            for x in [-0.5, -0.45, 0.45, 0.5] {
                plank(&mut out, at + Vec3::new(x, 0.016, 0.), Vec3::splat(0.004));
            }
        }
        (out, planks)
    }
    #[test]
    fn planks_stay_whole_and_nails_go() {
        let (full, planks) = stack();
        // Edges alone get stuck far above the first, and tear at the second.
        for budget in [20, 100] {
            let low = reduce(&full, budget, true).unwrap();
            let points: Vec<Vec3> = low.vertices.iter().map(|v| Vec3::from(v.pos)).collect();
            let shells = split(&points, &low.indices);
            assert!(low.indices.len() / 3 <= 30 * 20, "{} triangles", low.indices.len() / 3);
            for &(at, size) in &planks {
                let near = |p: &Vec3| ((*p - at).abs() - size / 2.).max_element() < 0.03;
                let own = shells.iter().find(|s| s.own.iter().all(|&t| low.indices[t as usize * 3..][..3].iter().all(|&i| near(&points[i as usize]))));
                let own = own.unwrap_or_else(|| panic!("{budget}: no whole plank at {at}"));
                assert!(own.size > size.length() * 0.97, "{budget}, {at}: {} of {}", own.size, size.length());
            }
        }
    }
    #[test]
    fn a_level_of_a_chain_stays_under_the_one_before() {
        let (full, _) = stack();
        let policy = super::super::SimplifyPolicy { chain: true, ..Default::default() };
        assert!(reduce(&full, 20, true).unwrap().indices.len() > 20 * 6);
        for budget in [200, 60, 20] {
            let low = super::super::reduce_with(&full, budget, true, policy, &mut 0.).unwrap();
            assert!(low.indices.len() <= budget * 6, "{} triangles for {budget}", low.indices.len() / 3);
        }
    }
    #[test]
    fn preserve_shells_relaxes_only_the_chain_budget_guard() {
        use super::super::{SimplifyPolicy, reduce_with};
        let (full, _) = stack();
        let policy = SimplifyPolicy {
            chain: true,
            preserve_shells: true,
            ..Default::default()
        };
        let large = reduce_with(&full, 20, true, policy, &mut 0.).unwrap();
        assert!(large.indices.len() > 20 * 6);
        let strict = |preserve_shells| SimplifyPolicy {
            preserve_shells,
            max_error: Some(0.01),
            ..policy
        };
        let a = reduce_with(&full, 20, true, strict(false), &mut 0.).unwrap();
        let b = reduce_with(&full, 20, true, strict(true), &mut 0.).unwrap();
        assert_eq!(a.indices, b.indices);
    }

    #[test]
    fn the_result_is_the_same_each_time_and_uses_only_old_vertices() {
        let (full, _) = stack();
        let low = reduce(&full, 100, true).unwrap();
        assert_eq!(low.indices, reduce(&full, 100, true).unwrap().indices);
        let same = |a: &ModelVertex, b: &ModelVertex| bytemuck::bytes_of(a) == bytemuck::bytes_of(b);
        assert!(low.vertices.iter().all(|v| full.vertices.iter().any(|w| same(v, w))));
    }
}
