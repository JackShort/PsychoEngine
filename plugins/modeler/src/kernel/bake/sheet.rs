//! Which place of a mesh every texel shows, one tile of the image at a time.
use crate::kernel::mesh::Mesh;
use glam::Vec2;

/// Texels along the side of a tile. Tiles are worked on side by side.
pub const TILE: usize = 64;
const EMPTY: u32 = u32::MAX;
/// Filtering at the rim of a chart reads up to one texel outside it.
const RIM: f32 = 1.;

/// A triangle and the shares of its second and third corner.
pub type Place = (u32, [f32; 2]);

pub struct Sheet {
    pub size: usize,
    /// Samples along each side of a texel.
    pub fine: usize,
    /// In texels.
    uv: Vec<[Vec2; 3]>,
    /// The triangles that each tile may show.
    tiles: Vec<Vec<u32>>,
    pub outside: f32,
}
#[derive(Default)]
pub struct Tile {
    /// Texel by texel the places of its samples, and where the next begins.
    pub places: Vec<Place>,
    pub ends: Vec<u32>,
    /// Whether the middle of a texel or any sample lies on a triangle.
    pub on: Vec<bool>,
    /// Texels that show two places.
    pub shared: usize,
}
impl Sheet {
    pub fn new(mesh: &Mesh, size: usize, fine: usize, taken: &dyn Fn(usize) -> bool) -> Self {
        let across = size.div_ceil(TILE);
        let uv: Vec<[Vec2; 3]> = mesh.triangles.iter().map(|t| t.map(|i| mesh.uvs[0].at[i as usize] * size as f32)).collect();
        let mut tiles = vec![vec![]; across * across];
        let (mut all, mut outside) = (0, 0);
        for (t, c) in uv.iter().enumerate().filter(|(t, _)| taken(*t)) {
            let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
            all += 1;
            outside += usize::from(lo.min_element() < -0.01 || hi.max_element() > size as f32 + 0.01 || !lo.is_finite() || !hi.is_finite());
            // Without area it is no place for a texel.
            if (c[1] - c[0]).perp_dot(c[2] - c[0]) == 0. {
                continue;
            }
            let cell = |p: Vec2| (p / TILE as f32).floor().clamp(Vec2::ZERO, Vec2::splat(across as f32 - 1.)).as_uvec2();
            let (a, b) = (cell(lo - RIM - 0.5), cell(hi + RIM + 0.5));
            for y in a.y..=b.y {
                (a.x..=b.x).for_each(|x| tiles[y as usize * across + x as usize].push(t as u32));
            }
        }
        Self { size, fine, uv, tiles, outside: outside as f32 / all.max(1) as f32 }
    }
    /// How many texels a triangle covers.
    pub fn area(&self, triangle: usize) -> f32 {
        let [a, b, c] = self.uv[triangle];
        (b - a).perp_dot(c - a).abs() / 2.
    }
    pub fn tiles(&self) -> usize {
        self.tiles.len()
    }
    /// The first texel of a tile and how many it has along each side.
    pub fn corner(&self, tile: usize) -> ([usize; 2], usize) {
        let across = self.size.div_ceil(TILE);
        ([tile % across * TILE, tile / across * TILE], TILE.min(self.size))
    }
    pub fn tile(&self, tile: usize) -> Tile {
        let ([x0, y0], side) = self.corner(tile);
        let (s, wide) = (self.fine, side * self.fine);
        let step = 1. / s as f32;
        let mut who = vec![(EMPTY, [0f32; 2]); wide * wide];
        let mut twice = vec![false; side * side];
        let middle = |i: usize, from: usize| from as f32 + (i as f32 + 0.5) * step;
        for &t in &self.tiles[tile] {
            let [a, b, c] = self.uv[t as usize];
            let det = (b - a).perp_dot(c - a);
            let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
            let span = |lo: f32, hi: f32, from: usize| {
                let k = |x: f32| ((x - from as f32) * s as f32).clamp(0., wide as f32) as usize;
                k(lo)..(k(hi) + 1).min(wide)
            };
            for j in span(lo.y, hi.y, y0) {
                for i in span(lo.x, hi.x, x0) {
                    let p = Vec2::new(middle(i, x0), middle(j, y0));
                    let (u, v) = ((p - a).perp_dot(c - a) / det, (b - a).perp_dot(p - a) / det);
                    if u < 0. || v < 0. || u + v > 1. {
                        continue;
                    }
                    let w = &mut who[j * wide + i];
                    if w.0 == EMPTY {
                        *w = (t, [u, v]);
                    } else if u.min(v).min(1. - u - v) > 1e-3 {
                        let [x, y] = w.1;
                        twice[j / s * side + i / s] |= x.min(y).min(1. - x - y) > 1e-3;
                    }
                }
            }
        }
        // Texels at the rim of a chart show the nearest place on it.
        let mut near = vec![(RIM, EMPTY, [0f32; 2]); side * side];
        let empty: Vec<bool> =
            (0..side * side).map(|k| (0..s * s).all(|m| who[(k / side * s + m / s) * wide + k % side * s + m % s].0 == EMPTY)).collect();
        if empty.contains(&true) {
            for &t in &self.tiles[tile] {
                let c = self.uv[t as usize];
                let (lo, hi) = (c[0].min(c[1]).min(c[2]) - RIM - 0.5, c[0].max(c[1]).max(c[2]) + RIM + 0.5);
                let span = |lo: f32, hi: f32, from: usize| {
                    let k = |x: f32| (x - from as f32).clamp(0., side as f32) as usize;
                    k(lo)..(k(hi) + 1).min(side)
                };
                for y in span(lo.y, hi.y, y0) {
                    for x in span(lo.x, hi.x, x0).filter(|x| empty[y * side + x]) {
                        let (d, at) = beside(c, Vec2::new((x + x0) as f32 + 0.5, (y + y0) as f32 + 0.5));
                        let n = &mut near[y * side + x];
                        if d < n.0 {
                            *n = (d, t, at);
                        }
                    }
                }
            }
        }
        let mut out = Tile { shared: twice.iter().filter(|t| **t).count(), ..Tile::default() };
        for k in 0..side * side {
            if empty[k] {
                if near[k].1 != EMPTY {
                    out.places.push((near[k].1, near[k].2));
                }
            } else {
                let samples = (0..s * s).map(|m| who[(k / side * s + m / s) * wide + k % side * s + m % s]);
                out.places.extend(samples.filter(|p| p.0 != EMPTY));
            }
            out.on.push(!empty[k]);
            out.ends.push(out.places.len() as u32);
        }
        out
    }
}
/// The nearest point on the sides of a triangle.
fn beside([a, b, c]: [Vec2; 3], p: Vec2) -> (f32, [f32; 2]) {
    let mut best = (f32::INFINITY, [0.; 2]);
    for (from, to, w0, w1) in [(a, b, [0., 0.], [1., 0.]), (b, c, [1., 0.], [0., 1.]), (c, a, [0., 1.], [0., 0.])] {
        let side = to - from;
        let t = ((p - from).dot(side) / side.length_squared().max(1e-12)).clamp(0., 1.);
        let d = p.distance(from + side * t);
        if d < best.0 {
            best = (d, [w0[0] + (w1[0] - w0[0]) * t, w0[1] + (w1[1] - w0[1]) * t]);
        }
    }
    best
}
