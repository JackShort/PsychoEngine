//! Triangulate flat outlines without losing a border point, then flip inner
//! edges until every one is locally Delaunay (Lawson, 1977).
use glam::{DVec2, DVec3};
use manifold_rust::{linalg::Vec2, polygon::triangulate_idx, types::PolyVert};
use std::collections::BTreeMap;

/// Two directions across a plane, so that `u`, `v` and the normal are
/// right-handed.
pub fn axes(normal: DVec3) -> [DVec3; 2] {
    let u = normal.any_orthonormal_vector();
    [u, normal.cross(u)]
}
pub fn flatten(p: DVec3, [u, v]: [DVec3; 2]) -> DVec2 {
    DVec2::new(p.dot(u), p.dot(v))
}
pub fn area(ring: &[DVec2]) -> f64 {
    let o = ring.first().copied().unwrap_or_default();
    (1..ring.len().saturating_sub(1)).map(|i| (ring[i] - o).perp_dot(ring[i + 1] - o)).sum::<f64>() / 2.
}

/// Outer rings turn counter-clockwise and holes clockwise. Each point carries
/// the index used in the result. None when the outline is not a valid area.
pub fn triangulate(rings: &[Vec<(u32, DVec2)>]) -> Option<Vec<[u32; 3]>> {
    let total: f64 = rings.iter().map(|r| area(&r.iter().map(|p| p.1).collect::<Vec<_>>())).sum();
    let points: Vec<(u32, DVec2)> = rings.iter().flatten().copied().collect();
    if total <= 0. || rings.iter().any(|r| r.len() < 3) {
        return None;
    }
    if let ([_, _, _], 1) = (points.as_slice(), rings.len()) {
        return Some(vec![[points[0].0, points[1].0, points[2].0]]);
    }
    let mut at = 0;
    let polygons = rings
        .iter()
        .map(|r| {
            r.iter()
                .map(|(_, p)| {
                    at += 1;
                    PolyVert { pos: Vec2 { x: p.x, y: p.y }, idx: at - 1 }
                })
                .collect()
        })
        .collect();
    let mut out: Vec<[usize; 3]> =
        triangulate_idx(&polygons, 1e-9, true).iter().map(|t| [t.x as usize, t.y as usize, t.z as usize]).collect();
    let p = |i: usize| points[i].1;
    let twice = |t: [usize; 3]| (p(t[1]) - p(t[0])).perp_dot(p(t[2]) - p(t[0]));
    let sum: f64 = out.iter().map(|&t| twice(t) / 2.).sum();
    let gross: f64 = out.iter().map(|&t| twice(t).abs() / 2.).sum();
    // Crossed outlines give folded triangles or the wrong amount of surface.
    if (sum - total).abs() > 1e-6 * total || gross - sum > 1e-6 * total {
        return None;
    }
    flip(&mut out, &p);
    Some(out.into_iter().map(|t| t.map(|i| points[i].0)).collect())
}

fn flip(triangles: &mut [[usize; 3]], p: &impl Fn(usize) -> DVec2) {
    // The triangle on the left of each directed edge.
    let mut left: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (i, t) in triangles.iter().enumerate() {
        for k in 0..3 {
            left.insert((t[k], t[(k + 1) % 3]), i);
        }
    }
    let mut stack: Vec<(usize, usize)> = left.keys().copied().filter(|(a, b)| a < b).collect();
    let mut budget = 40 * triangles.len() + 100;
    while let Some((a, b)) = stack.pop() {
        budget -= 1;
        if budget == 0 {
            return;
        }
        let (Some(&s), Some(&t)) = (left.get(&(a, b)), left.get(&(b, a))) else { continue };
        let far = |t: usize| *triangles[t].iter().find(|&&i| i != a && i != b).unwrap_or(&a);
        let (c, d) = (far(s), far(t));
        if c == a || d == a || c == d || left.contains_key(&(c, d)) || left.contains_key(&(d, c)) {
            continue;
        }
        let (pa, pb, pc, pd) = (p(a), p(b), p(c), p(d));
        // The other diagonal must stay inside the pair.
        let (one, two) = ((pd - pa).perp_dot(pc - pa), (pb - pd).perp_dot(pc - pd));
        let least = 1e-9 * pc.distance_squared(pd);
        if one <= least || two <= least {
            continue;
        }
        // Opposite angles above a half turn mean the edge should flip.
        let turn = |x: DVec2| {
            let (u, v) = (pa - x, pb - x);
            u.perp_dot(v).abs().atan2(u.dot(v))
        };
        if turn(pc) + turn(pd) <= std::f64::consts::PI + 1e-9 {
            continue;
        }
        triangles[s] = [a, d, c];
        triangles[t] = [d, b, c];
        left.remove(&(a, b));
        left.remove(&(b, a));
        for i in [s, t] {
            let x = triangles[i];
            for k in 0..3 {
                left.insert((x[k], x[(k + 1) % 3]), i);
            }
        }
        stack.extend([(a, d), (d, b), (b, c), (c, a)].map(|(x, y)| (x.min(y), x.max(y))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn border_points_on_a_straight_side_are_kept() {
        let ring = [[0., 0.], [1., 0.], [2., 0.], [3., 0.], [3., 1.], [0., 1.]];
        let ring = ring.iter().enumerate().map(|(i, p)| (i as u32 + 10, DVec2::from_array(*p))).collect();
        let t = triangulate(&[ring]).unwrap();
        assert_eq!(t.len(), 4);
        for i in 10..16 {
            assert!(t.iter().flatten().any(|&x| x == i));
        }
    }
    #[test]
    fn inner_edges_take_the_rounder_diagonal() {
        // A hole in a wide plate. No triangle may span the hole's far side.
        let hole = (0..24).rev().map(|i| f64::from(i) * std::f64::consts::TAU / 24.).map(|a| [a.cos(), a.sin()]);
        let outer = [[-9., -2.], [9., -2.], [9., 2.], [-9., 2.]];
        let number = |list: Vec<[f64; 2]>, from: u32| (from..).zip(list.into_iter().map(DVec2::from_array)).collect::<Vec<_>>();
        let rings = [number(outer.to_vec(), 0), number(hole.collect(), 4)];
        let p = |i: u32| rings.iter().flatten().find(|x| x.0 == i).unwrap().1;
        for [a, b, c] in triangulate(&rings).unwrap() {
            for [a, b, c] in [[a, b, c], [b, c, a], [c, a, b]] {
                // Delaunay: no other point sees a side at a wider angle.
                let sees = |x: DVec2| (p(a) - x).perp_dot(p(b) - x).abs().atan2((p(a) - x).dot(p(b) - x));
                let left = |x: DVec2| (p(b) - p(a)).perp_dot(x - p(a)) > 1e-9;
                let hidden = |x: DVec2| x.length() > 1.5 && x.x * p(c).x < 0.;
                for i in 0..28 {
                    assert!(!left(p(i)) || hidden(p(i)) || sees(p(i)) <= sees(p(c)) + 1e-6);
                }
            }
        }
    }
    #[test]
    fn a_crossed_outline_is_refused() {
        let bow = [[0., 0.], [2., 2.], [2., 0.], [0., 1.]];
        let bow = bow.iter().enumerate().map(|(i, p)| (i as u32, DVec2::from_array(*p))).collect();
        assert_eq!(triangulate(&[bow]), None);
    }
}
