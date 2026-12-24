//! How a texture lies on a mesh.
use crate::kernel::mesh::Mesh;
use glam::DVec2;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    /// How unevenly the texture is pulled, as the L2 stretch of Sander,
    /// Snyder, Gortler and Hoppe, "Texture Mapping Progressive Meshes" (2001),
    /// for the scale that suits the mesh best. 1 is even everywhere.
    pub stretch: f64,
    /// Texture sides for a metre, over the whole area.
    pub density: f64,
    /// The densest tenth of the area against the thinnest tenth.
    pub spread: f64,
    /// Share of the area whose texture is mirrored.
    pub mirrored: f64,
    /// Share of the area that a single point or line of the texture covers.
    pub collapsed: f64,
}

pub fn layout(mesh: &Mesh, uv: &[glam::Vec2]) -> Layout {
    let (mut area, mut flat, mut pull, mut mirrored, mut collapsed) = (0., 0., 0., 0., 0.);
    let mut own: Vec<(f64, f64)> = vec![];
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let size = mesh.cross(t).length() / 2.;
        if size < 1e-14 {
            continue;
        }
        let [a, b, c] = mesh.corners(t);
        let w: [DVec2; 3] = tri.map(|i| uv[i as usize].as_dvec2());
        let (d1, d2) = (w[1] - w[0], w[2] - w[0]);
        let r = d1.perp_dot(d2);
        area += size;
        if r.abs() < 1e-14 {
            collapsed += size;
            continue;
        }
        let along_u = ((b - a) * d2.y - (c - a) * d1.y) / r;
        let along_v = ((c - a) * d1.x - (b - a) * d2.x) / r;
        // The mean square of the two singular values, metres for one side.
        pull += (along_u.length_squared() + along_v.length_squared()) / 2. * size;
        flat += r.abs() / 2.;
        // V runs down the image, so a texture that reads the right way round
        // has its corners the other way.
        if r > 0. {
            mirrored += size;
        }
        own.push(((r.abs() / 2. / size).sqrt(), size));
    }
    let used = area - collapsed;
    if used <= 0. {
        return Layout { collapsed: if area > 0. { 1. } else { 0. }, ..Layout::default() };
    }
    own.sort_by(|a, b| a.0.total_cmp(&b.0));
    let at = |share: f64| {
        let mut sum = 0.;
        own.iter().find(|x| { sum += x.1; sum >= used * share }).map_or(0., |x| x.0)
    };
    let density = (flat / used).sqrt();
    Layout {
        stretch: (pull / used).sqrt() * density,
        density,
        spread: at(0.9) / at(0.1).max(1e-12),
        mirrored: mirrored / area,
        collapsed: collapsed / area,
    }
}
