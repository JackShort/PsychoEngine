//! Vertex tangents. A model vertex carries a unit tangent along the
//! texture's +U in the plane of its normal, and a handedness that turns
//! `cross(normal, tangent)` toward -V, up the image, as glTF has it: a normal
//! map's red runs along the tangent and its green along that bitangent, and
//! so do an anisotropy direction's. Normal maps and anisotropy read that
//! frame, which varies smoothly across triangles, in place of the U and V
//! directions of each triangle on its own.
//!
//! Four signed bytes, as the normal: XYZ in 1/127 steps and the handedness
//! as ±127. A zero handedness holds no tangent, and the forward shader then
//! takes the frame from screen derivatives as it did before tangents.
//!
//! An authored tangent (glTF `TANGENT`) is kept. The rest are generated in
//! the manner of MikkTSpace: each triangle's +U direction, projected into the
//! plane of the vertex normal, is summed over the triangles around a vertex,
//! weighted by the angle each makes there. Vertices split only by colour,
//! joints or another attribute share one sum, so the frame stays smooth
//! across those seams. Triangles that mirror the texture sum apart, and the
//! side with more angle wins.
use super::ModelVertex;
use glam::{Mat3, Vec2, Vec3};
use std::collections::HashMap;

/// A zero vector or handedness encodes as no tangent.
pub fn encode(tangent: Vec3, handedness: f32) -> [i8; 4] {
    let t = tangent.normalize_or_zero();
    if t == Vec3::ZERO || handedness == 0. || !handedness.is_finite() {
        return [0; 4];
    }
    let q = |x: f32| (x * 127.).round().clamp(-127., 127.) as i8;
    [q(t.x), q(t.y), q(t.z), if handedness < 0. { -127 } else { 127 }]
}

/// The unit tangent and its handedness, ±1, when the vertex has one.
pub fn decode(v: [i8; 4]) -> Option<(Vec3, f32)> {
    if v[3] == 0 {
        return None;
    }
    let t = Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32).normalize_or_zero();
    (t != Vec3::ZERO).then_some((t, (v[3] as f32).signum()))
}

fn normal(v: &ModelVertex) -> Vec3 {
    Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize_or_zero()
}

/// The tangent after the vertex moved by `linear`, whose normal is already
/// turned: the tangent turns with the surface, and a mirroring transform
/// flips the handedness.
pub fn transform(v: &mut ModelVertex, linear: Mat3) {
    let Some((t, w)) = decode(v.tangent) else { return };
    let n = normal(v);
    let moved = linear * t;
    let flat = moved - n * moved.dot(n);
    v.tangent = encode(flat, w * linear.determinant().signum());
}

/// Fill every vertex of a triangle list that holds no tangent. Returns how
/// many vertices it filled; a vertex whose triangles have no usable texture
/// directions keeps none.
pub fn generate(vertices: &mut [ModelVertex], indices: &[u32]) -> usize {
    if !vertices.iter().any(|v| v.tangent[3] == 0) {
        return 0;
    }
    // One corner for each position, normal and texture coordinate.
    let mut corners = HashMap::new();
    let corner = vertices
        .iter()
        .map(|v| {
            let key = (v.pos.map(f32::to_bits), [v.normal[0], v.normal[1], v.normal[2]], v.uv.map(f32::to_bits));
            let next = corners.len();
            *corners.entry(key).or_insert(next)
        })
        .collect::<Vec<_>>();
    // Angle-weighted sums of +U per corner, for each handedness.
    let mut sum = vec![[Vec3::ZERO; 2]; corners.len()];
    let mut weight = vec![[0f32; 2]; corners.len()];
    for tri in indices.chunks_exact(3) {
        let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
        if ids.iter().any(|&i| i >= vertices.len()) {
            continue;
        }
        let p = ids.map(|i| Vec3::from_array(vertices[i].pos));
        let uv = ids.map(|i| Vec2::from_array(vertices[i].uv));
        let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
        let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
        let r = d1.x * d2.y - d2.x * d1.y;
        if r.abs() < 1e-20 || !r.is_finite() {
            continue;
        }
        let along_u = (e1 * d2.y - e2 * d1.y) / r;
        let along_v = (e2 * d1.x - e1 * d2.x) / r;
        if !along_u.is_finite() || !along_v.is_finite() {
            continue;
        }
        for k in 0..3 {
            let i = ids[k];
            let a = (p[(k + 1) % 3] - p[k]).normalize_or_zero();
            let b = (p[(k + 2) % 3] - p[k]).normalize_or_zero();
            let angle = a.dot(b).clamp(-1., 1.).acos();
            let n = normal(&vertices[i]);
            let t = (along_u - n * along_u.dot(n)).normalize_or_zero();
            if t == Vec3::ZERO || !angle.is_finite() || angle <= 0. {
                continue;
            }
            let side = usize::from(n.cross(t).dot(along_v) < 0.);
            sum[corner[i]][side] += t * angle;
            weight[corner[i]][side] += angle;
        }
    }
    let mut filled = 0;
    for (i, v) in vertices.iter_mut().enumerate() {
        if v.tangent[3] != 0 {
            continue;
        }
        let c = corner[i];
        let side = usize::from(weight[c][1] > weight[c][0]);
        let n = normal(v);
        let t = sum[c][side] - n * sum[c][side].dot(n);
        if t.length_squared() > 1e-12 {
            // cross(n, t) along +V needs the handedness that turns it over.
            v.tangent = encode(t, if side == 0 { -1. } else { 1. });
            filled += 1;
        }
    }
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A UV sphere of `rings` by `segments`, U around and V down from the
    /// north pole, wound outward.
    pub(crate) fn sphere(rings: u32, segments: u32) -> (Vec<ModelVertex>, Vec<u32>) {
        let mut vertices = vec![];
        for r in 0..=rings {
            for s in 0..=segments {
                let (u, v) = (s as f32 / segments as f32, r as f32 / rings as f32);
                let (theta, phi) = (u * std::f32::consts::TAU, v * std::f32::consts::PI);
                let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), -phi.sin() * theta.sin());
                vertices.push(ModelVertex::new(n * 0.5, n, Vec2::new(u, v)));
            }
        }
        let mut indices = vec![];
        let row = segments + 1;
        for r in 0..rings {
            for s in 0..segments {
                let [a, b, c, d] = [r * row + s, r * row + s + 1, (r + 1) * row + s, (r + 1) * row + s + 1];
                indices.extend([a, c, b, b, c, d]);
            }
        }
        (vertices, indices)
    }

    #[test]
    fn generated_tangents_follow_u_around_a_coarse_sphere() {
        let (mut vertices, indices) = sphere(12, 24);
        let filled = generate(&mut vertices, &indices);
        // The poles' U directions cancel; every other vertex gets one.
        assert!(filled >= vertices.len() - 2 * 25);
        for (i, v) in vertices.iter().enumerate() {
            let (r, s) = (i / 25, i % 25);
            if r == 0 || r == 12 {
                continue;
            }
            let (t, w) = decode(v.tangent).unwrap();
            // +U runs eastward: around the axis, against the -Z sweep of theta.
            let theta = s as f32 / 24. * std::f32::consts::TAU;
            let east = Vec3::new(-theta.sin(), 0., -theta.cos());
            // A seam vertex sees one side, whose chord runs half a segment off.
            let close = if s == 0 || s == 24 { (std::f32::consts::PI / 24.).cos() - 0.002 } else { 0.999 };
            assert!(t.dot(east) > close, "vertex {i}: {t} against {east}");
            // +V runs down from the north pole; the bitangent runs up.
            let n = normal(v);
            let north = n.cross(t) * w;
            assert!(north.y > 0. || r == 6, "vertex {i}: {north}");
        }
    }

    #[test]
    fn a_mirrored_texture_flips_the_handedness_and_authored_tangents_stay() {
        let quad = |flip: f32| {
            let n = Vec3::Y;
            let v = |x: f32, z: f32| ModelVertex::new(Vec3::new(x, 0., z), n, Vec2::new(0.5 + flip * x, 0.5 + z));
            (vec![v(-1., -1.), v(1., -1.), v(-1., 1.), v(1., 1.)], vec![0u32, 2, 1, 1, 2, 3])
        };
        let (mut plain, indices) = quad(1.);
        let (mut mirrored, _) = quad(-1.);
        generate(&mut plain, &indices);
        generate(&mut mirrored, &indices);
        let (t, w) = decode(plain[0].tangent).unwrap();
        let (tm, wm) = decode(mirrored[0].tangent).unwrap();
        assert!(t.dot(Vec3::X) > 0.999 && tm.dot(Vec3::NEG_X) > 0.999);
        // +V runs along +Z; cross(+Y, +X) already points the other way, up
        // the image.
        assert_eq!((w, wm), (1., -1.));
        // A tangent already there is kept.
        let mut authored = quad(1.).0;
        authored[0].tangent = encode(Vec3::Z, -1.);
        assert_eq!(generate(&mut authored, &indices), 3);
        assert_eq!(decode(authored[0].tangent), Some((Vec3::Z, -1.)));
        // No usable texture directions, no tangent.
        let mut flat = quad(0.).0;
        for v in &mut flat {
            v.uv = [0.5, 0.5];
        }
        assert_eq!(generate(&mut flat, &indices), 0);
        assert!(flat.iter().all(|v| v.tangent == [0; 4]));
    }

    #[test]
    fn vertices_split_by_colour_alone_share_one_tangent() {
        // A flat strip of two quads. Texture V shears one way on the left and
        // the other on the right, so +U runs along (1, 0, ±0.5) in each half.
        // The middle column is split into two vertices of different colour.
        let v = |x: f32, z: f32, shear: f32| ModelVertex::new(Vec3::new(x, 0., z), Vec3::Y, Vec2::new(x, z - shear * x));
        let mut vertices = vec![
            v(-1., -1., 0.5), v(0., -1., 0.5), v(-1., 1., 0.5), v(0., 1., 0.5),
            v(0., -1., -0.5), v(1., -1., -0.5), v(0., 1., -0.5), v(1., 1., -0.5),
        ];
        for split in &mut vertices[4..] {
            split.color = [255, 0, 0, 255];
        }
        let indices = [0u32, 2, 1, 1, 2, 3, 4, 6, 5, 5, 6, 7];
        generate(&mut vertices, &indices);
        assert_eq!((vertices[1].tangent, vertices[3].tangent), (vertices[4].tangent, vertices[6].tangent));
        // The shared tangent lies between the two halves.
        let (t, _) = decode(vertices[1].tangent).unwrap();
        assert!(t.dot(Vec3::X) > 0.999, "{t}");
        let (left, _) = decode(vertices[0].tangent).unwrap();
        assert!(left.dot(Vec3::new(1., 0., 0.5).normalize()) > 0.999, "{left}");
    }

    #[test]
    fn a_mirroring_transform_flips_the_handedness() {
        let mut v = ModelVertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO);
        v.tangent = encode(Vec3::X, 1.);
        transform(&mut v, Mat3::from_diagonal(Vec3::new(-1., 1., 1.)));
        assert_eq!(decode(v.tangent), Some((Vec3::NEG_X, -1.)));
        transform(&mut v, Mat3::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let (t, w) = decode(v.tangent).unwrap();
        assert!(t.dot(Vec3::Z) > 0.999 && w == -1.);
    }
}
