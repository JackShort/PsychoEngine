//! A small software renderer, so that every shape can be looked at.
use glam::DVec3;
use pe_modeler::kernel::solid::{Solid, SurfaceKind};
use std::collections::HashMap;

pub struct Canvas {
    pub size: [usize; 2],
    pub pixels: Vec<[u8; 3]>,
}
impl Canvas {
    pub fn save(&self, path: &std::path::Path) {
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut e = png::Encoder::new(&mut out, self.size[0] as u32, self.size[1] as u32);
        e.set_color(png::ColorType::Rgb);
        let bytes: Vec<u8> = self.pixels.iter().flatten().copied().collect();
        e.write_header().unwrap().write_image_data(&bytes).unwrap();
    }
    /// Lay equal tiles out in rows.
    pub fn sheet(tiles: &[Self], columns: usize) -> Self {
        let [w, h] = tiles[0].size;
        let rows = tiles.len().div_ceil(columns);
        let mut out = Self { size: [w * columns, h * rows], pixels: vec![[255; 3]; w * columns * h * rows] };
        for (i, t) in tiles.iter().enumerate() {
            for y in 0..h {
                let at = (i / columns * h + y) * w * columns + i % columns * w;
                out.pixels[at..at + w].copy_from_slice(&t.pixels[y * w..(y + 1) * w]);
            }
        }
        out
    }
}
pub struct View {
    /// Towards the viewer.
    pub from: DVec3,
    pub at: DVec3,
    /// Half the height of the picture in metres.
    pub half: f64,
    pub wire: bool,
    /// Hide the side of a plane through the model's middle this points to.
    pub cut: Option<DVec3>,
}
impl View {
    pub fn whole(s: &Solid, from: DVec3, wire: bool) -> Self {
        let b = s.bounds().unwrap();
        Self { from, at: b.center(), half: b.size().length() * 0.46, wire, cut: None }
    }
}

/// Smooth normals inside curved surfaces and across bevels, faces weighted by
/// area, and hard edges elsewhere.
fn normals(s: &Solid) -> Vec<[DVec3; 3]> {
    let mut around: HashMap<u32, Vec<usize>> = HashMap::new();
    for (t, c) in s.triangles.iter().enumerate() {
        for &i in c {
            around.entry(i).or_default().push(t);
        }
    }
    let kind = |t: usize| s.surfaces[s.owner[t] as usize].kind;
    let angle = |t: usize, i: u32| {
        let c = s.triangles[t];
        let k = c.iter().position(|&x| x == i).unwrap();
        let [a, b, d] = [0, 1, 2].map(|o| s.points[c[(k + o) % 3] as usize]);
        (b - a).angle_between(d - a)
    };
    (0..s.triangles.len())
        .map(|t| {
            s.triangles[t].map(|i| {
                if kind(t) == SurfaceKind::Flat {
                    return s.normal(t);
                }
                // A bevel takes the normal of a flat neighbour at its border.
                let near = || around[&i].iter().copied().filter(|&o| s.normal(o).dot(s.normal(t)) > 0.5);
                let flat: DVec3 =
                    near().filter(|&o| kind(o) == SurfaceKind::Flat && kind(t) == SurfaceKind::Bevel).map(|o| s.normal(o)).sum();
                if flat != DVec3::ZERO {
                    return flat.normalize();
                }
                near()
                    .filter(|&o| s.owner[o] == s.owner[t] || kind(o) == SurfaceKind::Bevel || kind(t) == SurfaceKind::Bevel)
                    .map(|o| s.normal(o) * angle(o, i))
                    .sum::<DVec3>()
                    .normalize_or(s.normal(t))
            })
        })
        .collect()
}

pub fn draw(s: &Solid, view: &View, size: [usize; 2]) -> Canvas {
    const FINE: usize = 2;
    let [w, h] = size.map(|x| x * FINE);
    let z = view.from.normalize();
    let x = DVec3::Y.cross(z).try_normalize().unwrap_or(DVec3::X);
    let y = z.cross(x);
    let scale = h as f64 / 2. / view.half;
    let eye = |p: DVec3| {
        let q = p - view.at;
        DVec3::new(w as f64 / 2. + q.dot(x) * scale, h as f64 / 2. - q.dot(y) * scale, q.dot(z))
    };
    let mut depth = vec![f64::MIN; w * h];
    let mut colour = vec![DVec3::splat(0.93); w * h];
    let (key, fill, half) = (
        (x * -0.5 + y * 0.9 + z * 0.75).normalize(),
        (x * 0.9 + y * -0.1 + z * 0.5).normalize(),
        (x * -0.35 + y * 0.55 + z).normalize(),
    );
    let shade = normals(s);
    let middle = s.bounds().unwrap().center();
    for (t, shade) in shade.iter().enumerate() {
        let c = s.corners(t).map(eye);
        let area = (c[1] - c[0]).truncate().perp_dot((c[2] - c[0]).truncate());
        // Screen y runs down, so faces towards the viewer turn negative.
        let back = area >= 0.;
        if area.abs() < 1e-9 {
            continue;
        }
        let bevel = s.surfaces[s.owner[t] as usize].kind == SurfaceKind::Bevel;
        let paint = match (back, bevel) {
            (true, _) if view.cut.is_some() => DVec3::new(0.25, 0.3, 0.45),
            (true, _) => DVec3::new(0.9, 0.1, 0.6),
            (_, true) => DVec3::new(0.78, 0.55, 0.34),
            _ => DVec3::new(0.50, 0.56, 0.63),
        };
        let span = |f: fn(f64, f64) -> f64, k: usize| f(f(c[0][k], c[1][k]), c[2][k]);
        let (x0, x1) = (span(f64::min, 0).max(0.) as usize, (span(f64::max, 0).ceil().max(0.) as usize).min(w));
        let (y0, y1) = (span(f64::min, 1).max(0.) as usize, (span(f64::max, 1).ceil().max(0.) as usize).min(h));
        let size = c.map(|p| p.truncate());
        for py in y0..y1 {
            for px in x0..x1 {
                let p = glam::DVec2::new(px as f64 + 0.5, py as f64 + 0.5);
                let b: [f64; 3] = std::array::from_fn(|k| (size[(k + 2) % 3] - size[(k + 1) % 3]).perp_dot(p - size[(k + 1) % 3]) / area);
                if b.iter().any(|&v| v < 0.) {
                    continue;
                }
                if let Some(n) = view.cut {
                    let q = s.corners(t);
                    if (q[0] * b[0] + q[1] * b[1] + q[2] * b[2] - middle).dot(n) > 1e-9 {
                        continue;
                    }
                }
                let d = c[0].z * b[0] + c[1].z * b[1] + c[2].z * b[2];
                let at = py * w + px;
                if d <= depth[at] {
                    continue;
                }
                depth[at] = d;
                let n = (shade[0] * b[0] + shade[1] * b[1] + shade[2] * b[2]).normalize_or(DVec3::Y);
                let light = 0.22 + 0.62 * n.dot(key).max(0.) + 0.22 * n.dot(fill).max(0.);
                let gloss = n.dot(half).max(0.).powi(40) * 0.35;
                colour[at] = paint * light + DVec3::splat(gloss);
                if view.wire {
                    // Distance in pixels from each side.
                    let near = (0..3)
                        .map(|k| b[k] * area.abs() / (size[(k + 1) % 3] - size[(k + 2) % 3]).length())
                        .fold(f64::MAX, f64::min);
                    if near < 0.8 {
                        colour[at] *= 0.25;
                    }
                }
            }
        }
    }
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for py in 0..size[1] {
        for px in 0..size[0] {
            let mut sum = DVec3::ZERO;
            for j in 0..FINE {
                for i in 0..FINE {
                    sum += colour[(py * FINE + j) * w + px * FINE + i];
                }
            }
            pixels.push((sum / (FINE * FINE) as f64 * 255.).clamp(DVec3::ZERO, DVec3::splat(255.)).to_array().map(|v| v as u8));
        }
    }
    Canvas { size, pixels }
}
