//! Does a closed mesh overlap itself? The library can answer exactly, but its
//! test takes most of the time of a cut. Contact is harmless here, so plain
//! numbers with a small tolerance are enough.
use crate::kernel::solid::WELD;
use glam::{DVec2, DVec3};
use manifold_rust::{impl_mesh::ManifoldImpl, types::Box};

struct Face {
    corners: [DVec3; 3],
    ids: [i32; 3],
    normal: DVec3,
}

pub fn overlaps_itself(m: &ManifoldImpl) -> bool {
    !overlaps(m, 1).is_empty()
}
/// Pairs of triangles that share more than their border, by the library's
/// numbers, and a point where each pair meets. Stops after `most`.
pub fn overlaps(m: &ManifoldImpl, most: usize) -> Vec<([usize; 2], DVec3)> {
    let (faces, boxes) = (faces(m), boxes(m));
    let mut found = vec![];
    m.collider.collisions_with_boxes(&boxes, true, |a, b| {
        if found.len() < most && a < b {
            found.extend(overlap(&faces[a], &faces[b]).map(|at| ([a, b], at)));
        }
    });
    found
}

/// Whether the exact engine can take these solids apart in a few seconds. Its
/// time goes with the number of triangles that cross, and with the square of
/// how many cross the same one: about a quarter of a millisecond for each pair.
/// Counting them is quick, and unlike a clock it gives the same answer always.
pub fn exact_is_quick(solids: &[&ManifoldImpl]) -> bool {
    let sets: Vec<(Vec<Face>, Vec<Box>)> = solids.iter().map(|m| (faces(m), boxes(m))).collect();
    let mut on: Vec<Vec<u32>> = sets.iter().map(|s| vec![0; s.0.len()]).collect();
    let mut work = 0;
    for i in 0..sets.len() {
        for j in i..sets.len() {
            let mut hits = vec![];
            solids[i].collider.collisions_with_boxes(&sets[j].1, i == j, |b, a| {
                if hits.len() <= WORK && (i != j || a < b) && overlap(&sets[i].0[a], &sets[j].0[b]).is_some() {
                    hits.push([a, b]);
                }
            });
            for [a, b] in hits {
                for (solid, face) in [(i, a), (j, b)] {
                    // The sum of these is the sum of squares.
                    work += CROWD + 2 * on[solid][face] as usize;
                    on[solid][face] += 1;
                }
            }
            if work > 2 * CROWD * WORK {
                return false;
            }
        }
    }
    true
}
/// Pairs that cross. At this many the engine needs some ten seconds.
const WORK: usize = 40_000;
/// One pair costs as much as this many squares.
const CROWD: usize = 1000;

fn faces(m: &ManifoldImpl) -> Vec<Face> {
    let point = |i: i32| {
        let p = m.vert_pos[i as usize];
        DVec3::new(p.x, p.y, p.z)
    };
    m.halfedge
        .chunks(3)
        .map(|h| {
            let ids = [h[0].start_vert, h[1].start_vert, h[2].start_vert];
            let corners = ids.map(point);
            let cross = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
            let longest = (0..3).map(|k| corners[k].distance(corners[(k + 1) % 3])).fold(0., f64::max);
            // A sliver has no plane worth testing. Its neighbours do.
            let normal = if cross.length() > WELD * longest { cross.normalize() } else { DVec3::ZERO };
            Face { corners, ids, normal }
        })
        .collect()
}
fn boxes(m: &ManifoldImpl) -> Vec<Box> {
    m.halfedge
        .chunks(3)
        .map(|h| Box {
            min: h.iter().map(|h| m.vert_pos[h.start_vert as usize]).reduce(|a, b| Box::from_points(a, b).min).unwrap_or_default(),
            max: h.iter().map(|h| m.vert_pos[h.start_vert as usize]).reduce(|a, b| Box::from_points(a, b).max).unwrap_or_default(),
        })
        .collect()
}

fn overlap(a: &Face, b: &Face) -> Option<DVec3> {
    if a.normal == DVec3::ZERO || b.normal == DVec3::ZERO {
        return None;
    }
    let (p, q) = (heights(a, b), heights(b, a));
    let apart = |h: [f64; 3]| h.iter().all(|x| *x > -WELD) || h.iter().all(|x| *x < WELD);
    if [p, q].iter().any(|h| h.iter().all(|x| x.abs() < WELD)) {
        let middle = a.corners.iter().chain(&b.corners).sum::<DVec3>() / 6.;
        return (a.normal.dot(b.normal).abs() > 0.999 && side_by_side(a, b)).then_some(middle);
    }
    // Neighbours around a corner meet only there.
    if apart(p) || apart(q) {
        return None;
    }
    pierces(a, p, b).or_else(|| pierces(b, q, a))
}
/// Heights of one triangle's corners over the other's plane. A shared corner
/// is exactly on it.
fn heights(of: &Face, over: &Face) -> [f64; 3] {
    [0, 1, 2].map(|k| {
        if over.ids.contains(&of.ids[k]) { 0. } else { (of.corners[k] - over.corners[0]).dot(over.normal) }
    })
}
/// Where an edge of `a` passes through `b`.
fn pierces(a: &Face, height: [f64; 3], b: &Face) -> Option<DVec3> {
    (0..3).find_map(|k| {
        let (h, g) = (height[k], height[(k + 1) % 3]);
        if h.min(g) > -WELD || h.max(g) < WELD {
            return None;
        }
        let (p, q) = (a.corners[k], a.corners[(k + 1) % 3]);
        let hit = p + (q - p) * (h / (h - g));
        // Past the tip of a needle a point is close to the lines along both
        // sides, but not to the sides.
        let inside = (0..3).all(|j| {
            let (u, v) = (b.corners[j], b.corners[(j + 1) % 3]);
            let (side, along) = ((v - u).normalize_or_zero(), hit - u);
            let out = side.cross(along).dot(b.normal);
            out >= 0. || out > -WELD && along.distance(side * along.dot(side).clamp(0., u.distance(v))) < WELD
        });
        inside.then_some(hit)
    })
}
/// Two triangles of one plane share some area, by separating axes.
fn side_by_side(a: &Face, b: &Face) -> bool {
    let (u, v) = super::mesh::plane(a.normal);
    let flat = |f: &Face| f.corners.map(|p| p - a.corners[0]).map(|p| DVec2::new(p.dot(u), p.dot(v)));
    let (p, q) = (flat(a), flat(b));
    ![p, q].iter().any(|t| {
        (0..3).any(|k| {
            let axis = (t[(k + 1) % 3] - t[k]).perp().normalize_or_zero();
            let span = |t: &[DVec2; 3]| t.iter().map(|p| p.dot(axis)).fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(x), h.max(x)));
            let ((a, b), (c, d)) = (span(&p), span(&q));
            b <= c + WELD || d <= a + WELD
        })
    })
}
