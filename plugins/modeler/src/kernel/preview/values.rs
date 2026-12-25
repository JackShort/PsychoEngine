//! What a mesh and its materials hold at each pixel, before any light. These
//! are the numbers that the game's renderer writes for its own views of a
//! surface (surface_views.wgsl and diagnostic_surface.wgsl of the render
//! crate), so the caller can give them the same colours.
use super::{
    canvas,
    material::{encode, linear},
    paint::{Inks, Tile, nearest},
    raster::{EMPTY, INSIDE, Role, SAMPLES, see},
};
use glam::{Vec2, Vec3, vec3};
use rayon::prelude::*;

/// Turns the numbers of a view, four for each pixel and the last of them 0
/// where nothing is, into sRGB for a picture of this width.
pub type Colours<'a> = &'a (dyn Fn(&str, &[[f32; 4]], u32) -> Vec<u8> + Sync);

/// The picture of each view, and how deep the model lies in it.
pub fn paint(tile: &Tile, views: &[&str], colours: Colours) -> (Vec<Vec<u8>>, Vec<f32>) {
    // The renderer leaves out what is out of focus, and glass hides what is behind it.
    let seen = see(tile.scene, tile.camera, tile.size, &|part, _| if tile.solid[part as usize] { Role::Show } else { Role::Skip });
    let (depth, _) = nearest(tile, &seen);
    let [wide, high] = tile.size;
    let inks = Inks::new();
    // One sample a pixel, so that no colour is a mixture of two.
    let id = |i: usize| if seen.cut(i * SAMPLES).is_some() { EMPTY } else { seen.ids[i * SAMPLES] };
    let place = |i: usize| ((i % wide) as f64 + 0.5, (i / wide) as f64 + 0.5);
    let out = views.iter().map(|view| {
        let values: Vec<[f32; 4]> = (0..wide * high)
            .into_par_iter()
            .map(|i| {
                let (x, y) = place(i);
                if id(i) == EMPTY { [0.; 4] } else { Vec3::from_array(tile.value(view, id(i), x, y)).extend(1.).to_array() }
            })
            .collect();
        let mut rgba = colours(view, &values, wide as u32);
        rgba.par_chunks_exact_mut(4).enumerate().for_each(|(i, p)| {
            let (x, y) = place(i);
            if let Some((solids, part)) = seen.cut(i * SAMPLES) {
                let c = inks.cap((solids.into(), part.into()), i % wide, i / wide);
                p[..3].copy_from_slice(&c.to_array().map(byte));
            } else if id(i) == EMPTY {
                p[..3].copy_from_slice(&canvas::DARK);
            } else if tile.wire {
                let c = vec3(p[0].into(), p[1].into(), p[2].into()) / 255.;
                let c = tile.wire(Vec3::from_array(c.to_array().map(linear)), id(i), &tile.hit(id(i), x, y));
                p[..3].copy_from_slice(&c.to_array().map(byte));
            }
            p[3] = 255;
        });
        rgba
    });
    (out.collect(), depth)
}
fn byte(x: f32) -> u8 {
    (encode(x) * 255.).round() as u8
}

impl Tile<'_> {
    fn value(&self, view: &str, id: u32, x: f64, y: f64) -> [f32; 3] {
        let (scene, t) = (self.scene, (id & !INSIDE) as usize);
        let mut hit = self.hit(id, x, y);
        let [a, b, c] = scene.triangles[t].map(|v| scene.normals[v as usize]);
        // Neither turned to the viewer nor by a texture.
        let n = (a * hit.weights.x + b * hit.weights.y + c * hit.weights.z).normalize_or(hit.g);
        match view {
            "position" => (hit.p.as_dvec3() + scene.center).as_vec3().to_array(),
            "geomNormals" => n.to_array(),
            "backfaces" => [f32::from(id & INSIDE == 0); 3],
            "matcap" => {
                let right = self.camera.up.as_vec3().cross(hit.view).normalize_or_zero();
                let n = if n.dot(hit.view) < 0. { -n } else { n };
                clay(vec3(n.dot(right), n.dot(hit.view.cross(right)), n.dot(hit.view))).to_array()
            }
            "uv" | "uvChecker" => {
                let [here, right, down] = [[0., 0.], [1., 0.], [0., 1.]].map(|[i, j]| self.uv(t, x + i, y + j));
                [here.x, here.y, (right - here).length().max((down - here).length())]
            }
            "tangents" | "bitangents" | "tangentSign" => {
                let [along, up] = self.texture_axes(t);
                let turn = n.cross(along).dot(up);
                let turn = if turn == 0. { 0. } else { turn.signum() };
                let tangent = (along - n * along.dot(n)).normalize_or_zero();
                match view {
                    "tangents" => tangent.to_array(),
                    "bitangents" => (n.cross(tangent) * turn).to_array(),
                    // The export stores what the coordinates say, never a sign of its own.
                    _ => [turn, turn, 0.],
                }
            }
            _ => {
                let (look, open) = self.material(id, &mut hit);
                match view {
                    "normals" => hit.n.to_array(),
                    "albedo" => look.color.to_array(),
                    _ => [look.roughness, look.metal, open],
                }
            }
        }
    }
    /// The place in the texture, also beyond the triangle's sides.
    fn uv(&self, t: usize, x: f64, y: f64) -> Vec2 {
        let Some([a, b, c]) = self.scene.uvs.get(t) else { return Vec2::ZERO };
        let [u, v] = self.across(t, x, y).unwrap_or_default().map(|x| x as f32);
        a + (b - a) * u + (c - a) * v
    }
    /// How the surface runs along +U and along -V, up the image. Zero where the
    /// coordinates have no area.
    fn texture_axes(&self, t: usize) -> [Vec3; 2] {
        let Some([ua, ub, uc]) = self.scene.uvs.get(t) else { return [Vec3::ZERO; 2] };
        let [a, b, c] = self.scene.corners(t);
        let (s, t) = (ub - ua, uc - ua);
        let area = s.perp_dot(t);
        if area.abs() < 1e-20 {
            return [Vec3::ZERO; 2];
        }
        [((b - a) * t.y - (c - a) * s.y) * area.signum(), ((b - a) * t.x - (c - a) * s.x) * area.signum()]
    }
}

/// Matte clay under a high lamp, a low one and a rim, as the renderer has it.
/// `n` is seen from +Z.
fn clay(n: Vec3) -> Vec3 {
    let key = vec3(-0.45, 0.65, 0.6).normalize();
    let fill = vec3(0.75, -0.3, 0.45).normalize();
    let lit = |d: Vec3| n.dot(d).clamp(0., 1.);
    let mut c = vec3(0.034, 0.031, 0.03) + vec3(0.46, 0.41, 0.37) * libm::powf((n.dot(key) * 0.85 + 0.15).clamp(0., 1.), 1.6);
    c += vec3(0.05, 0.06, 0.078) * lit(fill);
    c += Vec3::splat(0.42) * libm::powf(lit((key + Vec3::Z).normalize()), 48.);
    let edge = (n.z / 0.45).clamp(0., 1.);
    c * (0.45 + 0.55 * edge * edge * (3. - 2. * edge))
}
