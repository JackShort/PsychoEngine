//! A small convex shape around a piece, for its fall and for what hits it.
use super::random;
use glam::{DVec3, IVec3, Vec3};

/// Corners in whole millimetres in the space of the model, and outward triangles.
pub struct Shell {
    pub points: Vec<i32>,
    pub triangles: Vec<u16>,
}
/// Share of its size by which a shell stays inside its piece, so that a loose piece does not
/// float on a corner that hardly exists.
const INSET: f32 = 0.04;

pub fn around(points: &[Vec3]) -> Shell {
    let (lo, hi) = points.iter().fold((Vec3::MAX, Vec3::MIN), |b, &p| (b.0.min(p), b.1.max(p)));
    let (centre, half) = ((lo + hi) * 0.5, ((hi - lo) * 0.5).max(Vec3::splat(0.02)));
    let mut far: Vec<Vec3> = vec![];
    for i in 0..27 {
        let way = IVec3::new(i % 3, i / 3 % 3, i / 9) - 1;
        if way == IVec3::ZERO {
            continue;
        }
        // Measured in its own proportions, so that a flat piece gets corners on all sides.
        let way = way.as_vec3().normalize() / half;
        let p = *points.iter().max_by(|a, b| (**a - centre).dot(way).total_cmp(&(**b - centre).dot(way))).unwrap();
        if far.iter().all(|q| ((p - *q) / half).length() > 0.12) {
            far.push(p);
        }
    }
    for turn in 0..12 {
        // Uneven corners in whole millimetres have no four in one plane, or else another try has.
        let size = half.min_element().min(1.) * (6. + 4. * turn as f32);
        let near: Vec<IVec3> = far
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let off = Vec3::from_array(std::array::from_fn(|k| random(turn, IVec3::splat(i as i32), k as u32) - 0.5));
                let p = centre + (p - centre) * (1. - INSET);
                ((p * 1000.) + off * size).round().as_ivec3()
            })
            .collect();
        if let Some(shell) = hull(&near) {
            return shell;
        }
    }
    let (a, b) = (((centre - half) * 1000.).round().as_ivec3(), ((centre + half) * 1000.).round().as_ivec3());
    let points = (0..8).flat_map(|k| [[a.x, b.x][k & 1], [a.y, b.y][k >> 1 & 1], [a.z, b.z][k >> 2]]).collect();
    let quads = [[0u16, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
    Shell { points, triangles: quads.iter().flat_map(|q| [q[0], q[1], q[2], q[0], q[2], q[3]]).collect() }
}
/// The convex hull of points in general position. None if four lie in one plane or it is thin.
fn hull(points: &[IVec3]) -> Option<Shell> {
    let p: Vec<DVec3> = points.iter().map(|p| p.as_dvec3()).collect();
    let mut faces = vec![];
    for a in 0..p.len() {
        for b in a + 1..p.len() {
            for c in b + 1..p.len() {
                let n = (p[b] - p[a]).cross(p[c] - p[a]).normalize_or_zero();
                if n == DVec3::ZERO {
                    return None;
                }
                let (mut above, mut below, mut flat) = (false, false, false);
                for (i, q) in p.iter().enumerate() {
                    if i != a && i != b && i != c {
                        let d = (*q - p[a]).dot(n);
                        above |= d > 0.;
                        below |= d < 0.;
                        flat |= d.abs() < 0.5;
                    }
                }
                if above != below {
                    if flat {
                        return None;
                    }
                    faces.push(if above { [a, c, b] } else { [a, b, c] });
                }
            }
        }
    }
    let mut number = vec![u16::MAX; p.len()];
    let mut out = Shell { points: vec![], triangles: vec![] };
    for f in &faces {
        for &i in f {
            if number[i] == u16::MAX {
                number[i] = (out.points.len() / 3) as u16;
                out.points.extend(points[i].to_array());
            }
            out.triangles.push(number[i]);
        }
    }
    let count = out.points.len() / 3;
    (count >= 4 && faces.len() == 2 * count - 4).then_some(out)
}
