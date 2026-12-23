//! The part of a map a model's triangles can sample, and its texels carried
//! a short way into the part they cannot.
//!
//! A hair, brow or lash card is cut tight around the painted strands, so the
//! card's border is part of its silhouette. Outside the border the map is
//! usually clear. Smaller mips mix that clear ground into the border texels,
//! the mask draws back inside the card and the card thins with distance.
//! Carrying the border texels outward keeps the mips of the used part made
//! of the used part.
use art::Vec2;
use image::RgbaImage;

/// A texel counts as used when its centre lies on a triangle. A sample at a
/// card's border also reaches half a texel past it, and that ring is carried
/// like the rest: left as painted it would be the nearest used texel to
/// everything outside, and the clear ground would be carried instead of the
/// card.
const MARGIN: f32 = 0.01;
/// Texels are carried this share of the map's longer edge: 16 texels of 512.
/// A card's border then holds down to the level where one texel spans that
/// reach. Carried further, the ground outside the cards outweighs them when
/// a cutout's cover is matched across mips and the strands inside fill in.
const REACH: u32 = 32;
/// Nothing is carried once this share of the map is in use.
const FULL: f32 = 0.9;

#[derive(Default)]
pub struct Usage {
    triangles: Vec<[Vec2; 3]>,
    whole: bool,
}

fn outside(p: Vec2, [a, b, c]: [Vec2; 3]) -> f32 {
    let side = |a: Vec2, b: Vec2| (b - a).perp_dot(p - a);
    let (ab, bc, ca) = (side(a, b), side(b, c), side(c, a));
    if (ab >= 0. && bc >= 0. && ca >= 0.) || (ab <= 0. && bc <= 0. && ca <= 0.) {
        // Inside, or on a triangle with no area, which the edges settle.
        if (b - a).perp_dot(c - a) != 0. {
            return 0.;
        }
    }
    let to = |a: Vec2, b: Vec2| {
        let d = b - a;
        let t = if d.length_squared() > 0. { ((p - a).dot(d) / d.length_squared()).clamp(0., 1.) } else { 0. };
        (a + d * t).distance(p)
    };
    to(a, b).min(to(b, c)).min(to(c, a))
}

impl Usage {
    /// Any texel may be sampled, so nothing is carried.
    pub fn all(&mut self) {
        self.whole = true;
    }
    pub fn add(&mut self, uv: &[Vec2], indices: &[u32]) {
        for t in indices.chunks_exact(3) {
            let corners = [t[0], t[1], t[2]].map(|i| uv.get(i as usize).copied());
            let [Some(a), Some(b), Some(c)] = corners else {
                return self.all();
            };
            if !(a.is_finite() && b.is_finite() && c.is_finite()) {
                return self.all();
            }
            self.triangles.push([a, b, c]);
        }
    }
    /// Texels a triangle can sample at this size. `None` when the map is in
    /// use nearly everywhere or a triangle repeats it.
    fn mask(&self, width: usize, height: usize) -> Option<Vec<bool>> {
        if self.whole || self.triangles.is_empty() || width.min(height) < 8 {
            return None;
        }
        let size = Vec2::new(width as f32, height as f32);
        let mut used = vec![false; width * height];
        for t in &self.triangles {
            let t = t.map(|p| p * size);
            let low = (t[0].min(t[1]).min(t[2]) - 1.).floor();
            let high = (t[0].max(t[1]).max(t[2]) + 1.).ceil();
            if high.x - low.x >= size.x || high.y - low.y >= size.y {
                return None;
            }
            for y in low.y as i64..high.y as i64 {
                let row = y.rem_euclid(height as i64) as usize * width;
                for x in low.x as i64..high.x as i64 {
                    let at = row + x.rem_euclid(width as i64) as usize;
                    if !used[at] && outside(Vec2::new(x as f32 + 0.5, y as f32 + 0.5), t) <= MARGIN {
                        used[at] = true;
                    }
                }
            }
        }
        let count = used.iter().filter(|u| **u).count();
        (count > 0 && (count as f32) < FULL * used.len() as f32).then_some(used)
    }
    /// Copy each unused texel near the used part from the used texel
    /// nearest to it. Returns how many texels changed place.
    pub fn carry(&self, image: &mut RgbaImage) -> usize {
        let (width, height) = (image.width() as usize, image.height() as usize);
        let Some(used) = self.mask(width, height) else {
            return 0;
        };
        // Nearest used texel by two sweeps over the eight neighbours.
        const NONE: u32 = u32::MAX;
        let mut from = (0..used.len() as u32).map(|i| if used[i as usize] { i } else { NONE }).collect::<Vec<_>>();
        let apart = |i: usize, source: u32| {
            let (dx, dy) = ((i % width) as i64 - (source as usize % width) as i64, (i / width) as i64 - (source as usize / width) as i64);
            dx * dx + dy * dy
        };
        let mut sweep = |order: &mut dyn Iterator<Item = usize>, steps: [(i64, i64); 4]| {
            for i in order {
                if used[i] {
                    continue;
                }
                let (x, y) = ((i % width) as i64, (i / width) as i64);
                let mut best = (if from[i] == NONE { i64::MAX } else { apart(i, from[i]) }, from[i]);
                for (dx, dy) in steps {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                        continue;
                    }
                    let source = from[ny as usize * width + nx as usize];
                    if source != NONE {
                        best = best.min((apart(i, source), source));
                    }
                }
                from[i] = best.1;
            }
        };
        sweep(&mut (0..used.len()), [(-1, 0), (0, -1), (-1, -1), (1, -1)]);
        sweep(&mut (0..used.len()).rev(), [(1, 0), (0, 1), (1, 1), (-1, 1)]);
        let reach = (width.max(height) as u32 / REACH).max(2) as i64;
        let pixels: &mut [u8] = image;
        let mut carried = 0;
        for i in 0..used.len() {
            let source = from[i];
            if used[i] || source == NONE || apart(i, source) > reach * reach {
                continue;
            }
            let texel: [u8; 4] = pixels[4 * source as usize..][..4].try_into().unwrap();
            if pixels[4 * i..][..4] != texel {
                pixels[4 * i..][..4].copy_from_slice(&texel);
                carried += 1;
            }
        }
        carried
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A card over the middle rows of a map, a clear ground around it.
    fn card(low: f32, high: f32) -> Usage {
        let mut usage = Usage::default();
        let uv = [Vec2::new(0.25, low), Vec2::new(0.75, low), Vec2::new(0.75, high), Vec2::new(0.25, high)];
        usage.add(&uv, &[0, 1, 2, 0, 2, 3]);
        usage
    }
    fn painted() -> RgbaImage {
        // Opaque wherever the card lies, with its own colour per column.
        RgbaImage::from_fn(64, 64, |x, y| {
            if (16..48).contains(&x) && (24..40).contains(&y) { Rgba([x as u8, 90, 40, 255]) } else { Rgba([0, 0, 0, 0]) }
        })
    }

    #[test]
    fn border_texels_reach_outward_and_no_further() {
        let mut image = painted();
        let carried = card(24. / 64., 40. / 64.).carry(&mut image);
        // Two texels of 64 on every side of a 32 by 16 card, corners rounded.
        assert!((180..=208).contains(&carried), "{carried}");
        // Used texels keep their values.
        assert_eq!(image.get_pixel(20, 30).0, [20, 90, 40, 255]);
        // Above the card each column repeats its border texel, and to the
        // left each row repeats the first column.
        assert_eq!(image.get_pixel(30, 23).0, [30, 90, 40, 255]);
        assert_eq!(image.get_pixel(30, 22).0, [30, 90, 40, 255]);
        assert_eq!(image.get_pixel(14, 30).0, [16, 90, 40, 255]);
        // Past the reach and far from the card nothing moves.
        assert_eq!(image.get_pixel(30, 21).0, [0, 0, 0, 0]);
        assert_eq!(image.get_pixel(30, 4).0, [0, 0, 0, 0]);
        assert_eq!(image.get_pixel(2, 30).0, [0, 0, 0, 0]);
    }

    #[test]
    fn a_card_keeps_its_border_at_small_mips() {
        // Share of the card that passes the hair cutoff at one level of the
        // cutout chain, by bilinear samples across the card's own rectangle.
        let inside = |image: &RgbaImage, edge: i32| {
            let mut level = vec![];
            art::material::Tile {
                slot: 0,
                edge: 64,
                flags: art::material::ALPHA | art::material::cutout(0.27),
                color: image.as_raw().clone(),
                response: vec![0; 4 * 64 * 64],
            }
            .levels(|n, color, _| {
                if n as i32 == edge {
                    level = color.to_vec()
                }
            });
            let at = |x: i32, y: i32| level[4 * (y.rem_euclid(edge) * edge + x.rem_euclid(edge)) as usize + 3] as f32;
            let (mut pass, mut all) = (0, 0);
            for j in 0..40 {
                for i in 0..160 {
                    let (u, v) = (0.25 + (i as f32 + 0.5) / 320., 29. / 64. + (j as f32 + 0.5) * 6. / 64. / 40.);
                    let (x, y) = (u * edge as f32 - 0.5, v * edge as f32 - 0.5);
                    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
                    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
                    let alpha = (at(x0, y0) * (1. - fx) + at(x0 + 1, y0) * fx) * (1. - fy)
                        + (at(x0, y0 + 1) * (1. - fx) + at(x0 + 1, y0 + 1) * fx) * fy;
                    all += 1;
                    pass += (alpha / 255. >= 0.27) as usize;
                }
            }
            pass as f32 / all as f32
        };
        // A solid strip six texels tall: less than two texels of the 16
        // texel level and under one of the 8 texel level.
        let usage = card(29. / 64., 35. / 64.);
        let source = RgbaImage::from_fn(64, 64, |x, y| {
            if (16..48).contains(&x) && (29..35).contains(&y) { Rgba([200, 90, 40, 255]) } else { Rgba([0, 0, 0, 0]) }
        });
        let mut filled = source.clone();
        usage.carry(&mut filled);
        for edge in [64, 32, 16] {
            assert_eq!(inside(&filled, edge), 1., "level {edge}");
        }
        // Left clear, the ground thins the strip from two levels down, and
        // by the 8 texel level an eighth of it is gone. Filled, the strip
        // keeps more than nine tenths there.
        assert_eq!(inside(&source, 64), 1.);
        assert!(inside(&source, 16) < 1.);
        assert!(inside(&source, 8) < 0.9 && inside(&filled, 8) > 0.95);
    }

    #[test]
    fn whole_and_repeating_maps_are_left_alone() {
        let mut image = painted();
        let before = image.clone();
        let mut whole = Usage::default();
        whole.add(&[Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y], &[0, 1, 2, 0, 2, 3]);
        assert_eq!(whole.carry(&mut image), 0);
        let mut tiled = Usage::default();
        tiled.add(&[Vec2::ZERO, Vec2::new(3., 0.), Vec2::new(0., 0.1)], &[0, 1, 2]);
        assert_eq!(tiled.carry(&mut image), 0);
        let mut unknown = card(0.4, 0.6);
        unknown.all();
        assert_eq!(unknown.carry(&mut image), 0);
        // An index past the coordinates means the reader and the mesh
        // disagree, so nothing is assumed about what is used.
        let mut broken = Usage::default();
        broken.add(&[Vec2::ZERO], &[0, 1, 2]);
        assert_eq!(broken.carry(&mut image), 0);
        assert_eq!(image, before);
    }

    #[test]
    fn a_card_across_the_seam_marks_both_sides() {
        let mut usage = Usage::default();
        usage.add(&[Vec2::new(0.9, 0.4), Vec2::new(1.1, 0.4), Vec2::new(1.1, 0.6), Vec2::new(0.9, 0.6)], &[0, 1, 2, 0, 2, 3]);
        let mask = usage.mask(64, 64).unwrap();
        assert!(mask[32 * 64 + 62] && mask[32 * 64 + 2]);
        assert!(!mask[32 * 64 + 32] && !mask[8 * 64 + 62]);
    }
}
