//! Root to tip direction of a fibre, one signed byte per model vertex.
//!
//! The byte is an angle around the vertex normal, measured from a reference
//! tangent that depends only on the stored normal. The vertex shader rebuilds
//! the same reference from the same bytes, so the direction follows skinning
//! without a second vector. Zero means no direction was stored: models cooked
//! before this existed read as zero and take the per-pixel UV direction.
use super::ModelVertex;
use glam::{Vec2, Vec3};
use std::collections::BTreeMap;

const STEPS: f32 = 127.;

fn unit(normal: [i8; 4]) -> Vec3 {
    Vec3::new(normal[0] as f32, normal[1] as f32, normal[2] as f32) / STEPS
}
/// The player shader holds the same lines. The axis is chosen from the stored
/// byte, an integer on both sides, so the two can never disagree.
fn frame(normal: [i8; 4], n: Vec3) -> (Vec3, Vec3) {
    let axis = if normal[1].unsigned_abs() > 114 { Vec3::X } else { Vec3::Y };
    let side = n.cross(axis).normalize_or(Vec3::X);
    (side, n.cross(side))
}
/// Angle byte for a direction, or zero when it has no part in the tangent plane.
pub fn encode(normal: [i8; 4], direction: Vec3) -> i8 {
    let n = unit(normal);
    let length = n.length();
    if !(length > 0.) || !direction.is_finite() {
        return 0;
    }
    let n = n / length;
    let flat = direction - n * n.dot(direction);
    if flat.length_squared() <= 1e-10 * direction.length_squared().max(1e-30) {
        return 0;
    }
    let (side, up) = frame(normal, n);
    // 254 even steps around the circle. Bytes ±k hold the angles ±(k-½)π/127.
    let turn = flat.dot(up).atan2(flat.dot(side)) * STEPS / std::f32::consts::PI;
    let step = (turn.abs() + 0.5).round().clamp(1., STEPS);
    (step * if turn < 0. { -1. } else { 1. }) as i8
}
pub fn decode(normal: [i8; 4]) -> Option<Vec3> {
    let byte = normal[3];
    if byte == 0 {
        return None;
    }
    let n = unit(normal).try_normalize()?;
    let (side, up) = frame(normal, n);
    let sign = if byte < 0 { -1. } else { 1. };
    let angle = (byte as f32 - 0.5 * sign) * std::f32::consts::PI / STEPS;
    Some(side * angle.cos() + up * angle.sin())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Vertices that already carried a direction, usually an authored one.
    pub kept: usize,
    /// Vertices that received a direction from the texture coordinates.
    pub assigned: usize,
    /// Vertices left at zero. The shader derives their direction per pixel.
    pub open: usize,
    /// Triangles whose coordinates span no area and so name no direction.
    pub collapsed: usize,
    /// Triangles on the less common side of texture space. A count above
    /// zero means some islands are mirror images of the others.
    pub mirrored: usize,
}

/// World direction of increasing V across one triangle. Dividing by the UV
/// determinant keeps root to tip on mirrored islands. Also reports whether
/// the triangle winds the other way in texture space. `None` when the
/// coordinates collapse to a line or a point at the scale of their own edges.
pub fn along_v(p: [Vec3; 3], uv: [Vec2; 3]) -> Option<(Vec3, bool)> {
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
    let det = d1.x * d2.y - d1.y * d2.x;
    let span = d1.length_squared() * d2.length_squared();
    if !(det * det > 1e-6 * span) || !det.is_finite() {
        return None;
    }
    let dir = (e2 * d1.x - e1 * d2.x) / det;
    dir.is_finite().then_some((dir, det < 0.))
}

/// Fill the direction byte of every vertex that lacks one from the gradient
/// of V. Vertices that share a position and a normal share one direction, so
/// a highlight crosses a UV seam without a step.
pub fn from_uv(vertices: &mut [ModelVertex], indices: &[u32]) -> Summary {
    let mut summary = Summary::default();
    let mut sum = vec![Vec3::ZERO; vertices.len()];
    let mut handed = [0usize; 2];
    for tri in indices.chunks_exact(3) {
        let v = [tri[0] as usize, tri[1] as usize, tri[2] as usize].map(|i| vertices[i]);
        let p = v.map(|v| Vec3::from_array(v.pos));
        let Some((dir, negative)) = along_v(p, v.map(|v| Vec2::from_array(v.uv))) else {
            summary.collapsed += 1;
            continue;
        };
        handed[negative as usize] += 1;
        // Weight by area: a sliver should not turn its neighbours.
        let area = (p[1] - p[0]).cross(p[2] - p[0]).length();
        let Some(dir) = dir.try_normalize() else { continue };
        for &i in tri {
            sum[i as usize] += dir * area;
        }
    }
    summary.mirrored = handed[0].min(handed[1]);
    let mut welded = BTreeMap::<([u32; 3], [i8; 3]), Vec3>::new();
    let key = |v: &ModelVertex| (v.pos.map(f32::to_bits), [v.normal[0], v.normal[1], v.normal[2]]);
    for (v, dir) in vertices.iter().zip(&sum) {
        *welded.entry(key(v)).or_default() += *dir;
    }
    for v in vertices.iter_mut() {
        if v.normal[3] != 0 {
            summary.kept += 1;
            continue;
        }
        v.normal[3] = encode(v.normal, welded[&key(v)]);
        if v.normal[3] == 0 {
            summary.open += 1;
        } else {
            summary.assigned += 1;
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::vec3;

    fn vertex(p: [f32; 3], n: Vec3, uv: [f32; 2]) -> ModelVertex {
        ModelVertex::new(p.into(), n, uv.into())
    }

    #[test]
    fn every_byte_survives_the_round_trip() {
        for n in [Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::Z, vec3(0.3, -0.8, 0.52), vec3(0.1, 0.93, -0.2)] {
            let normal = ModelVertex::new(Vec3::ZERO, n, Vec2::ZERO).normal;
            assert_eq!(decode(normal), None);
            for byte in (-127i8..=127).filter(|&b| b != 0) {
                let stored = [normal[0], normal[1], normal[2], byte];
                let dir = decode(stored).unwrap();
                assert!((dir.length() - 1.).abs() < 1e-5);
                assert!(dir.dot(unit(normal).normalize()).abs() < 1e-5);
                assert_eq!(encode(normal, dir * 3.5), byte);
            }
        }
    }

    #[test]
    fn a_direction_keeps_its_heading_within_a_step() {
        let normal = ModelVertex::new(Vec3::ZERO, vec3(0.2, 0.4, 0.89), Vec2::ZERO).normal;
        let n = unit(normal).normalize();
        for i in 0..720 {
            let a = i as f32 * 0.5f32.to_radians();
            let (side, up) = frame(normal, n);
            let dir = side * a.cos() + up * a.sin();
            let back = decode([normal[0], normal[1], normal[2], encode(normal, dir)]).unwrap();
            // Half of one of 254 steps.
            assert!(back.dot(dir) > (0.72f32.to_radians()).cos(), "{i}");
        }
        assert_eq!(encode(normal, n * 4.), 0);
        assert_eq!(encode(normal, Vec3::NAN), 0);
        assert_eq!(encode([0; 4], Vec3::X), 0);
    }

    /// Two cards hang side by side. The second is a mirror image in texture
    /// space, as a symmetric beard or a lash strip usually is.
    fn cards() -> (Vec<ModelVertex>, Vec<u32>) {
        let n = Vec3::Z;
        let vertices = vec![
            vertex([0., 1., 0.], n, [0., 0.]),
            vertex([1., 1., 0.], n, [1., 0.]),
            vertex([1., 0., 0.], n, [1., 1.]),
            vertex([0., 0., 0.], n, [0., 1.]),
            vertex([2., 1., 0.], n, [1., 0.]),
            vertex([3., 1., 0.], n, [0., 0.]),
            vertex([3., 0., 0.], n, [0., 1.]),
            vertex([2., 0., 0.], n, [1., 1.]),
        ];
        (vertices, vec![0, 3, 2, 0, 2, 1, 4, 7, 6, 4, 6, 5])
    }

    #[test]
    fn mirrored_islands_keep_root_to_tip() {
        let (mut vertices, indices) = cards();
        let summary = from_uv(&mut vertices, &indices);
        assert_eq!(summary, Summary { assigned: 8, mirrored: 2, ..Summary::default() });
        for v in &vertices {
            // V grows downwards on both cards.
            assert!(decode(v.normal).unwrap().dot(Vec3::NEG_Y) > 0.999, "{v:?}");
        }
        // The bare cross term of the old shader pointed up on one card and
        // down on the other.
        let raw = |t: [usize; 3]| {
            let p = t.map(|i| Vec3::from_array(vertices[i].pos));
            let uv = t.map(|i| Vec2::from_array(vertices[i].uv));
            (p[2] - p[0]) * (uv[1] - uv[0]).x - (p[1] - p[0]) * (uv[2] - uv[0]).x
        };
        assert!(raw([0, 3, 2]).y * raw([4, 7, 6]).y < 0.);
    }

    #[test]
    fn collapsed_coordinates_stay_open_and_authored_bytes_stay() {
        let n = Vec3::Z;
        let mut vertices = vec![
            vertex([0., 1., 0.], n, [0.5, 0.5]),
            vertex([1., 1., 0.], n, [0.5, 0.5]),
            vertex([1., 0., 0.], n, [0.5, 0.5]),
            // A line in texture space: three points with the same U.
            vertex([4., 1., 0.], n, [0.2, 0.]),
            vertex([5., 1., 0.], n, [0.2, 0.4]),
            vertex([5., 0., 0.], n, [0.2, 1.]),
        ];
        vertices[0].normal[3] = encode(vertices[0].normal, Vec3::X);
        let summary = from_uv(&mut vertices, &[0, 1, 2, 3, 4, 5]);
        assert_eq!(summary, Summary { kept: 1, open: 5, collapsed: 2, ..Summary::default() });
        assert!(decode(vertices[0].normal).unwrap().dot(Vec3::X) > 0.999);
        assert!(vertices[1..].iter().all(|v| v.normal[3] == 0));
    }

    #[test]
    fn the_scale_of_the_coordinates_does_not_change_the_answer() {
        for scale in [1e-4f32, 1., 4096.] {
            let (mut vertices, indices) = cards();
            for v in &mut vertices {
                v.uv = v.uv.map(|x| x * scale);
                v.pos = v.pos.map(|x| x * scale);
            }
            let summary = from_uv(&mut vertices, &indices);
            assert_eq!((summary.assigned, summary.collapsed), (8, 0), "{scale}");
        }
    }

    #[test]
    fn a_seam_shares_one_direction() {
        // Two triangles meet along an edge with split texture coordinates
        // whose V axes differ by 40 degrees.
        let n = Vec3::Z;
        let turn = 40f32.to_radians();
        let (s, c) = turn.sin_cos();
        let mut vertices = vec![
            vertex([0., 1., 0.], n, [0., 0.]),
            vertex([0., 0., 0.], n, [0., 1.]),
            vertex([-1., 0., 0.], n, [-1., 1.]),
            vertex([0., 1., 0.], n, [0.5, 0.]),
            vertex([0., 0., 0.], n, [0.5 + s, c]),
            vertex([1., 0., 0.], n, [0.5 + s + c, c - s]),
        ];
        from_uv(&mut vertices, &[0, 2, 1, 3, 4, 5]);
        assert_eq!(vertices[0].normal[3], vertices[3].normal[3]);
        assert_eq!(vertices[1].normal[3], vertices[4].normal[3]);
        let shared = decode(vertices[0].normal).unwrap();
        let lone = decode(vertices[2].normal).unwrap();
        assert!(shared.dot(lone) < 0.97 && shared.dot(lone) > 0.9);
    }
}
