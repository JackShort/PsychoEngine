//! Surfaces read from a finished model's textures.
use super::{material::Look, paint::Hit, scene::Scene};
use crate::kernel::finish::Finish;
use glam::{Vec2, Vec3};

/// The material at a hit, with the normal turned by the texture, and how open
/// it lies. `pixel` is
/// the size of a picture's pixel at the hit, in metres.
pub fn look(finish: &Finish, scene: &Scene, triangle: usize, hit: &mut Hit, pixel: f32) -> Option<(Look, f32)> {
    let tag = scene.tags[triangle];
    if finish.textured.get(tag.look as usize) != Some(&true) {
        return None;
    }
    let uv = scene.uvs.get(triangle)?;
    let w = hit.weights;
    let at = uv[0] * w.x + uv[1] * w.y + uv[2] * w.z;
    let [a, b, c] = scene.corners(triangle);
    let (e1, e2, d1, d2) = (b - a, c - a, uv[1] - uv[0], uv[2] - uv[0]);
    let det = d1.perp_dot(d2);
    // How many texels one pixel covers, shorter when seen edge on.
    let area = e1.cross(e2).length();
    let coat = scene.coats.get(triangle).filter(|c| c.0 > 0);
    let size = coat.map_or(finish.size(), |c| finish.tiles[c.0 as usize - 1].image.size() as u32);
    let texel = if area > 0. { (det.abs() / area).sqrt() * size as f32 } else { 0. };
    let tilt = hit.g.dot(hit.view).abs().max(0.1).sqrt();
    let width = pixel * texel / tilt * 0.8;
    let mut s = match coat {
        Some(c) => finish.repeated(c.0 as usize - 1, at.to_array(), width),
        None => finish.sample(at.to_array(), width),
    };
    if let Some((_, [a, b, c])) = coat {
        s.color *= *a * w.x + *b * w.y + *c * w.z;
    }
    if det.abs() > 1e-20 {
        let right = (e1 * d2.y - e2 * d1.y) / det;
        let right = (right - hit.n * right.dot(hit.n)).normalize_or_zero();
        // Images count downward, so up is against v.
        let down = (e2 * d1.x - e1 * d2.x) / det;
        let up = hit.n.cross(right);
        let up = if up.dot(down) > 0. { -up } else { up };
        let n = (right * s.normal.x + up * s.normal.y + hit.n * s.normal.z).normalize_or(hit.n);
        let facing = n.dot(hit.view);
        hit.n = if facing < 0.02 { (n + hit.view * (0.02 - facing)).normalize() } else { n };
    }
    let look = Look {
        color: s.color,
        metal: s.metal,
        roughness: s.rough,
        glow: if finish.lit(tag.look) { s.glow.min(Vec3::splat(4.)) } else { scene.looks[tag.look as usize].glow },
        opacity: 1.,
    };
    Some((look, s.occlusion))
}
/// How near a point of a triangle is to each corner, summing to one.
pub fn weights([a, b, c]: [Vec3; 3], p: Vec3) -> Vec3 {
    let n = (b - a).cross(c - a);
    let area = n.length_squared().max(1e-30);
    let v = (p - a).cross(c - a).dot(n) / area;
    let w = (b - a).cross(p - a).dot(n) / area;
    Vec3::new(1. - v - w, v, w)
}
/// The place in the texture of a point on a triangle.
pub fn within([a, b, c]: [Vec3; 3], uv: [[f32; 2]; 3], p: Vec3) -> Vec2 {
    let [x, y, z] = uv.map(Vec2::from_array);
    if p == a || p == b || p == c {
        return if p == a { x } else if p == b { y } else { z };
    }
    let n = (b - a).cross(c - a);
    let area = n.length_squared().max(1e-30);
    let v = (p - a).cross(c - a).dot(n) / area;
    let w = (b - a).cross(p - a).dot(n) / area;
    x + (y - x) * v + (z - x) * w
}
/// Empty when the model has no textures.
pub fn corners(finish: Option<&Finish>, part: usize) -> &[[[f32; 2]; 3]] {
    finish.and_then(|f| f.uvs.get(part)).map_or(&[], Vec::as_slice)
}
pub const NONE: [Vec2; 3] = [Vec2::ZERO; 3];
