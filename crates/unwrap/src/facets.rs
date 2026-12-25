//! Which triangles lie side by side, and which lie in one plane.
use super::Shape;
use glam::DVec3;

/// Triangles of one surface this close to parallel form one facet.
pub const COPLANAR: f64 = 0.0087; // 0.5 degrees
/// A triangle thinner than this in metres has no direction of its own.
const SLIVER: f64 = 1e-6;
const NONE: u32 = u32::MAX;

/// Connected coplanar triangles of one surface.
pub struct Facet {
    pub normal: DVec3,
    pub area: f64,
    pub center: DVec3,
    /// From the centre to the furthest corner.
    pub radius: f64,
    pub surface: u32,
}

/// The half edge on the other side of each half edge, or none for a hole or
/// an edge with more than two faces. Half edge `3t + k` leaves corner `k`.
pub fn mates(solid: Shape) -> Vec<u32> {
    let mut list: Vec<(u64, u32)> = Vec::with_capacity(solid.triangles.len() * 3);
    for (t, c) in solid.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            list.push((u64::from(a.min(b)) << 32 | u64::from(a.max(b)), (t * 3 + k) as u32));
        }
    }
    list.sort_unstable();
    let leaves = |h: u32| solid.triangles[h as usize / 3][h as usize % 3];
    let mut out = vec![NONE; list.len()];
    for pair in list.chunk_by(|a, b| a.0 == b.0) {
        if let [(_, a), (_, b)] = *pair
            && leaves(a) != leaves(b)
        {
            out[a as usize] = b;
            out[b as usize] = a;
        }
    }
    out
}

fn between(a: DVec3, b: DVec3) -> f64 {
    libm::atan2(a.cross(b).length(), a.dot(b))
}

/// The facet of each triangle, and the facets.
pub fn facets(solid: Shape, mates: &[u32]) -> (Vec<u32>, Vec<Facet>) {
    let cross: Vec<DVec3> = (0..solid.triangles.len()).map(|t| solid.cross(t)).collect();
    let thin: Vec<bool> = (0..solid.triangles.len())
        .map(|t| {
            let [a, b, c] = solid.corners(t);
            let longest = a.distance_squared(b).max(b.distance_squared(c)).max(c.distance_squared(a));
            cross[t].length() <= SLIVER * longest.sqrt()
        })
        .collect();
    let mut of = vec![NONE; cross.len()];
    let mut out: Vec<Facet> = vec![];
    let mut stack = vec![];
    // Slivers join whatever reaches them first and only then stand alone.
    for seeds in [false, true] {
        for seed in 0..cross.len() {
            if of[seed] != NONE || thin[seed] != seeds {
                continue;
            }
            let id = out.len() as u32;
            let normal = cross[seed].normalize_or_zero();
            let (mut sum, mut center, mut area) = (DVec3::ZERO, DVec3::ZERO, 0.);
            of[seed] = id;
            stack.push(seed);
            while let Some(t) = stack.pop() {
                let size = cross[t].length();
                sum += cross[t];
                area += size * 0.5;
                center += solid.corners(t).into_iter().sum::<DVec3>() * size;
                for k in 0..3 {
                    let mate = mates[t * 3 + k];
                    if mate == NONE {
                        continue;
                    }
                    let u = mate as usize / 3;
                    if of[u] == NONE
                        && solid.owner[u] == solid.owner[seed]
                        && (thin[u] || between(normal, cross[u]) < COPLANAR)
                    {
                        of[u] = id;
                        stack.push(u);
                    }
                }
            }
            out.push(Facet {
                normal: sum.normalize_or(DVec3::Y),
                area,
                center: if area > 0. { center / (area * 6.) } else { solid.corners(seed)[0] },
                radius: 0.,
                surface: solid.owner[seed],
            });
        }
    }
    for (t, &f) in of.iter().enumerate() {
        let f = &mut out[f as usize];
        f.radius = solid.corners(t).into_iter().fold(f.radius, |m, p| m.max(p.distance(f.center)));
    }
    (of, out)
}
