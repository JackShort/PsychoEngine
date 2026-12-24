//! Which point of the model every texel shows.
use super::form::{Form, Near};
use crate::kernel::{model::Model, unwrap::Layout};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

pub const EMPTY: u32 = u32::MAX;

/// One textured triangle, in its part's space.
pub struct Face {
    pub part: u32,
    pub triangle: u32,
    pub corners: [Vec3; 3],
    pub normals: [Vec3; 3],
    pub normal: Vec3,
    pub chart: u32,
    /// Metres for one texel to the right and one texel up, with direction.
    pub right: Vec3,
    pub up: Vec3,
    /// In texels.
    uv: [Vec2; 3],
}
impl Face {
    pub fn point(&self, w: [f32; 2]) -> Vec3 {
        let [a, b, c] = self.corners;
        a + (b - a) * w[0] + (c - a) * w[1]
    }
    pub fn smooth(&self, w: [f32; 2]) -> Vec3 {
        let [a, b, c] = self.normals;
        (a + (b - a) * w[0] + (c - a) * w[1]).normalize_or(self.normal)
    }
}
pub struct Texels {
    pub size: usize,
    pub faces: Vec<Face>,
    /// The face at each texel, or `EMPTY`.
    pub face: Vec<u32>,
    /// Weights of the face's second and third corners.
    pub at: Vec<[f32; 2]>,
    /// Which of `rims` tells about a texel near a rounded edge, or `EMPTY`.
    rim: Vec<u32>,
    /// The shares of a texel on rounded outer edges and in inner corners.
    rims: Vec<[Near; 2]>,
}

impl Texels {
    pub fn new(model: &Model, layout: &Layout, forms: &[Option<Form>], size: usize) -> Self {
        let n = size as f32;
        let mut faces = vec![];
        let mut charts = vec![];
        for (i, list) in layout.charts.iter().enumerate() {
            let Some(form) = &forms[i] else { continue };
            let solid = &model.parts[i].solid;
            for (c, _) in list.iter().zip(&layout.loose[i]).filter(|(_, l)| !**l) {
                let start = faces.len();
                for &t in &c.triangles {
                    let corners = solid.corners(t as usize).map(|p| p.as_vec3());
                    let uv = layout.uvs[i][t as usize].map(|p| Vec2::from_array(p) * n);
                    // Solve for the steps in space that match a step in the image.
                    let (e1, e2) = (corners[1] - corners[0], corners[2] - corners[0]);
                    let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
                    let det = d1.perp_dot(d2);
                    let safe = if det.abs() < 1e-9 { f32::INFINITY } else { det };
                    faces.push(Face {
                        part: i as u32,
                        triangle: t,
                        normals: form.shaded.triangles[t as usize].map(|v| form.shaded.normals[v as usize].as_vec3()),
                        normal: solid.normal(t as usize).as_vec3(),
                        chart: charts.len() as u32,
                        right: (e1 * d2.y - e2 * d1.y) / safe,
                        up: -(e2 * d1.x - e1 * d2.x) / safe,
                        corners,
                        uv,
                    });
                }
                charts.push(start..faces.len());
            }
        }
        // A texel whose middle just misses the chart still shows its rim.
        type Hit = (u32, u32, [f32; 2], f32);
        let found: Vec<Vec<Hit>> = charts
            .par_iter()
            .map(|range| range.clone().flat_map(|f| cover(f as u32, &faces[f], size)).collect())
            .collect();
        let near: Vec<Vec<(u32, [Near; 2])>> = charts.par_iter().map(|range| rims(&faces[range.clone()], forms, size)).collect();
        let mut out = Self { size, faces, face: vec![EMPTY; size * size], at: vec![[0.; 2]; size * size], rim: vec![EMPTY; size * size], rims: vec![] };
        let mut away = vec![f32::INFINITY; size * size];
        for (i, f, w, d) in found.into_iter().flatten() {
            if d < away[i as usize] {
                (away[i as usize], out.face[i as usize], out.at[i as usize]) = (d, f, w);
            }
        }
        for (chart, list) in near.into_iter().enumerate() {
            for (i, r) in list {
                // Other charts may pass close by.
                if out.face[i as usize] != EMPTY && out.faces[out.face[i as usize] as usize].chart == chart as u32 {
                    out.rim[i as usize] = out.rims.len() as u32;
                    out.rims.push(r);
                }
            }
        }
        out
    }
    pub fn bands(&self, i: usize) -> [Near; 2] {
        self.rims.get(self.rim[i] as usize).copied().unwrap_or_default()
    }
}

/// How much of each texel's surroundings, two texels wide, lies on rounded
/// edges of one chart.
fn rims(faces: &[Face], forms: &[Option<Form>], size: usize) -> Vec<(u32, [Near; 2])> {
    let band = |f: &Face| forms[f.part as usize].as_ref().map_or([0.; 2], |form| form.bands[f.triangle as usize]);
    if faces.iter().all(|f| band(f) == [0.; 2]) {
        return vec![];
    }
    let reach = |f: &Face| {
        let [a, b, c] = f.uv;
        let lo = (a.min(b).min(c) - 1.5).ceil().max(Vec2::ZERO).as_uvec2();
        let hi = (a.max(b).max(c) + 0.5).floor().min(Vec2::splat(size as f32 - 1.)).as_uvec2();
        (lo, hi)
    };
    let (lo, hi) = faces.iter().map(reach).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or_default();
    let wide = (hi.x + 1).saturating_sub(lo.x) as usize;
    #[derive(Clone, Copy, Default)]
    struct Sum {
        rims: [Near; 2],
        all: f32,
    }
    let mut sums = vec![Sum::default(); wide * (hi.y + 1).saturating_sub(lo.y) as usize];
    // Rounded edges first, then all else where they are seen.
    for edges in [true, false] {
        for f in faces {
            let [edge, crease] = band(f);
            if edges != (edge > 0. || crease > 0.) {
                continue;
            }
            let (from, to) = reach(f);
            for y in from.y..=to.y {
                for x in from.x..=to.x {
                    let sum = &mut sums[(y - lo.y) as usize * wide + (x - lo.x) as usize];
                    if !edges && sum.all == 0. {
                        continue;
                    }
                    let area = overlap(f.uv, Vec2::new(x as f32 + 0.5, y as f32 + 0.5));
                    sum.all += area;
                    if edges {
                        let r = &mut sum.rims[usize::from(crease > edge)];
                        r.edge += edge * area;
                        r.crease += crease * area;
                        r.share += area;
                    }
                }
            }
        }
    }
    let mut out = vec![];
    for (i, s) in sums.iter().enumerate().filter(|(_, s)| s.all > 0.) {
        let mean = |r: Near| {
            let k = 1. / r.share.max(1e-12);
            Near { edge: r.edge * k, crease: r.crease * k, share: r.share / s.all }
        };
        out.push((((i / wide + lo.y as usize) * size + i % wide + lo.x as usize) as u32, s.rims.map(mean)));
    }
    out
}

/// The part of a triangle within one of `middle` along both axes.
fn overlap(t: [Vec2; 3], middle: Vec2) -> f32 {
    let mut shape = [Vec2::ZERO; 8];
    let mut count = 3;
    for (s, p) in shape.iter_mut().zip(t) {
        *s = p - middle;
    }
    for out in [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y] {
        let (from, n) = (shape, count);
        count = 0;
        for i in 0..n {
            let (a, b) = (from[i], from[(i + 1) % n]);
            let (da, db) = (1. - a.dot(out), 1. - b.dot(out));
            if da >= 0. {
                shape[count] = a;
                count += 1;
            }
            if (da >= 0.) != (db >= 0.) {
                shape[count] = a + (b - a) * (da / (da - db));
                count += 1;
            }
        }
    }
    (0..count).map(|i| shape[i].perp_dot(shape[(i + 1) % count])).sum::<f32>().abs() * 0.5
}

/// Texels within `RIM` texels of a face: index, face, weights and distance.
/// Filtering at the rim of a chart reads up to one texel outside it.
fn cover(id: u32, f: &Face, size: usize) -> Vec<(u32, u32, [f32; 2], f32)> {
    const RIM: f32 = 1.0;
    let [a, b, c] = f.uv;
    let lo = (a.min(b).min(c) - RIM - 0.5).floor().max(Vec2::ZERO);
    let hi = (a.max(b).max(c) + RIM + 0.5).ceil().min(Vec2::splat(size as f32));
    let mut out = vec![];
    let det = (b - a).perp_dot(c - a);
    for y in lo.y as usize..hi.y as usize {
        for x in lo.x as usize..hi.x as usize {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let (mut u, mut v) = (-1., -1.);
            if det != 0. {
                u = (p - a).perp_dot(c - a) / det;
                v = (b - a).perp_dot(p - a) / det;
            }
            if u >= 0. && v >= 0. && u + v <= 1. {
                out.push(((y * size + x) as u32, id, [u, v], 0.));
                continue;
            }
            // The nearest point on the triangle's sides.
            let mut best = (f32::INFINITY, [0.; 2]);
            for (from, to, w0, w1) in [(a, b, [0., 0.], [1., 0.]), (b, c, [1., 0.], [0., 1.]), (c, a, [0., 1.], [0., 0.])] {
                let side = to - from;
                let t = ((p - from).dot(side) / side.length_squared().max(1e-12)).clamp(0., 1.);
                let d = p.distance(from + side * t);
                if d < best.0 {
                    best = (d, [w0[0] + (w1[0] - w0[0]) * t, w0[1] + (w1[1] - w0[1]) * t]);
                }
            }
            if best.0 < RIM {
                out.push(((y * size + x) as u32, id, best.1, best.0));
            }
        }
    }
    out
}
