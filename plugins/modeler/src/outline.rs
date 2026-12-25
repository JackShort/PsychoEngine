//! Find the thing in a photograph, and measure how far two outlines are from
//! each other.
use glam::DVec2;

/// Colours further from the background than this belong to the thing.
const FAR: f64 = 26.;
/// A closed-off patch this close to the background is a hole to look through.
const SAME: f64 = 9.;

/// What of a picture is filled, row by row from the top.
#[derive(Clone)]
pub struct Mask {
    pub width: usize,
    pub height: usize,
    pub fill: Vec<bool>,
}
impl Mask {
    pub fn new(width: usize, height: usize, inside: impl Fn(usize, usize) -> bool) -> Self {
        Self { width, height, fill: (0..width * height).map(|i| inside(i % width, i / width)).collect() }
    }
    pub fn holds(&self, x: usize, y: usize) -> bool {
        self.fill[y * self.width + x]
    }
    pub fn count(&self) -> usize {
        self.fill.iter().filter(|f| **f).count()
    }
    /// The filled pixels beside an empty one. The frame is no outline: there
    /// the picture ends and not the thing.
    pub fn edge(&self) -> Vec<DVec2> {
        let mut out = vec![];
        for y in 0..self.height {
            for x in 0..self.width {
                let open = |dx: isize, dy: isize| {
                    let (x, y) = (x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
                    x < self.width && y < self.height && !self.holds(x, y)
                };
                if self.holds(x, y) && (open(1, 0) || open(-1, 0) || open(0, 1) || open(0, -1)) {
                    out.push(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
                }
            }
        }
        out
    }
    /// Shared area over covered area, 1 for the same outline.
    pub fn overlap(&self, other: &Self) -> f64 {
        let (mut both, mut either) = (0usize, 0usize);
        for (a, b) in self.fill.iter().zip(&other.fill) {
            both += usize::from(*a && *b);
            either += usize::from(*a || *b);
        }
        both as f64 / either.max(1) as f64
    }
}

/// How far each place of `from` is from the nearest of `to`.
pub fn distances(from: &[DVec2], to: &[DVec2]) -> Vec<f64> {
    use rayon::prelude::*;
    from.par_iter().map(|p| to.iter().map(|q| p.distance_squared(*q)).fold(f64::INFINITY, f64::min).sqrt()).collect()
}

/// The background as three planes, one for each colour: light falls off
/// across a wall, but slowly.
struct Ground([[f64; 3]; 3]);
impl Ground {
    fn at(&self, x: f64, y: f64) -> [f64; 3] {
        self.0.map(|[a, b, c]| a + b * x + c * y)
    }
    fn far(&self, x: f64, y: f64, p: [u8; 4]) -> f64 {
        let g = self.at(x, y);
        (0..3).map(|c| (f64::from(p[c]) - g[c]).abs()).fold(0., f64::max)
    }
    /// Least squares over these samples. x and y run from -1 to 1.
    fn fit(list: &[&(f64, f64, [u8; 4])], flat: bool) -> Option<Self> {
        let n = list.len() as f64;
        if list.is_empty() {
            return None;
        }
        let mean = |f: &dyn Fn(&(f64, f64, [u8; 4])) -> f64| list.iter().map(|s| f(s)).sum::<f64>() / n;
        let (mx, my) = (mean(&|s| s.0), mean(&|s| s.1));
        let (xx, yy, xy) = (mean(&|s| (s.0 - mx).powi(2)), mean(&|s| (s.1 - my).powi(2)), mean(&|s| (s.0 - mx) * (s.1 - my)));
        let det = xx * yy - xy * xy;
        Some(Self(std::array::from_fn(|c| {
            let v = |s: &(f64, f64, [u8; 4])| f64::from(s.2[c]);
            let m = mean(&v);
            // Along one side alone nothing says how it goes on across.
            if flat || det < 0.02 {
                return [m, 0., 0.];
            }
            let (vx, vy) = (mean(&|s| (s.0 - mx) * (v(s) - m)), mean(&|s| (s.1 - my) * (v(s) - m)));
            let (b, k) = ((vx * yy - vy * xy) / det, (vy * xx - vx * xy) / det);
            [m - b * mx - k * my, b, k]
        })))
    }
}

/// The thing in a picture: by transparency, or by an even background, which
/// is looked for at the border where `model` is not. None where the
/// background is busy or the thing fills the frame.
pub fn find(image: &image::RgbaImage, model: Option<&Mask>) -> Option<Mask> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let at = |x: usize, y: usize| image.get_pixel(x as u32, y as u32).0;
    let clear = image.pixels().filter(|p| p.0[3] < 128).count();
    if clear * 100 > w * h {
        return Some(Mask::new(w, h, |x, y| at(x, y)[3] >= 128)).filter(|m| m.count() > 0);
    }
    let span = |x: usize, n: usize| (x as f64 + 0.5) / n as f64 * 2. - 1.;
    // Near the model's own outline the border may show the thing.
    let slack = w.max(h) / 40;
    let covered = |x: usize, y: usize| {
        model.is_some_and(|m| {
            (x.saturating_sub(slack)..=(x + slack).min(w - 1)).step_by(2).any(|x| m.holds(x, y)) || (y.saturating_sub(slack)..=(y + slack).min(h - 1)).step_by(2).any(|y| m.holds(x, y))
        })
    };
    // Once around the picture.
    let border: Vec<(usize, usize)> = (0..w).map(|x| (x, 0)).chain((1..h).map(|y| (w - 1, y))).chain((0..w - 1).rev().map(|x| (x, h - 1))).chain((1..h - 1).rev().map(|y| (0, y))).collect();
    let samples: Vec<(f64, f64, [u8; 4])> = border.iter().filter(|(x, y)| !covered(*x, *y)).map(|&(x, y)| (span(x, w), span(y, h), at(x, y))).collect();
    if samples.len() * 20 < border.len() {
        return None;
    }
    // Start from the commonest colour that is smooth, then let it slope. Fur
    // or grass may fill more of the border than the wall behind it.
    let middle: [f64; 3] = {
        let mut bins = std::collections::BTreeMap::<[u8; 3], usize>::new();
        let near = |a: [u8; 4], b: [u8; 4]| (0..3).all(|c| a[c].abs_diff(b[c]) < 8);
        for w in samples.windows(4).filter(|w| near(w[0].2, w[1].2) && near(w[1].2, w[2].2) && near(w[0].2, w[3].2)) {
            *bins.entry([w[0].2[0] / 24, w[0].2[1] / 24, w[0].2[2] / 24]).or_default() += 1;
        }
        let top = bins.iter().max_by_key(|b| b.1)?.0;
        let mine: Vec<_> = samples.iter().filter(|s| (0..3).all(|c| (s.2[c] / 24).abs_diff(top[c]) <= 1)).collect();
        std::array::from_fn(|c| mine.iter().map(|s| f64::from(s.2[c])).sum::<f64>() / mine.len() as f64)
    };
    let mut ground = Ground(middle.map(|m| [m, 0., 0.]));
    for (turn, reach) in [48., 40., 32., FAR, FAR].into_iter().enumerate() {
        let near: Vec<_> = samples.iter().filter(|s| ground.far(s.0, s.1, s.2) < reach).collect();
        ground = Ground::fit(&near, turn == 0)?;
    }
    let fits = |x: usize, y: usize, limit: f64| ground.far(span(x, w), span(y, h), at(x, y)) < limit;
    // It shows on most of the border, or in a few long stretches beside a
    // thing that leaves the picture. A busy one has many short ones.
    let good: Vec<bool> = samples.iter().map(|s| ground.far(s.0, s.1, s.2) < FAR).collect();
    let even = good.iter().filter(|g| **g).count();
    let long: usize = good.chunk_by(|a, b| a == b).filter(|c| c[0] && c.len() * 40 >= border.len()).map(<[bool]>::len).sum();
    if even * 100 < samples.len() * 65 && (long * 100 < border.len() * 8 || long * 4 < even * 3) {
        return None;
    }
    // The background is what can be reached from the border.
    let mut out = vec![true; w * h];
    let mut open: Vec<usize> = border.iter().filter(|(x, y)| !covered(*x, *y) && fits(*x, *y, FAR)).map(|(x, y)| y * w + x).collect();
    open.iter().for_each(|&i| out[i] = false);
    let around = |i: usize| {
        let (x, y) = (i % w, i / w);
        [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten()
    };
    while let Some(i) = open.pop() {
        for j in around(i) {
            if out[j] && fits(j % w, j / w, FAR) {
                out[j] = false;
                open.push(j);
            }
        }
    }
    // Patches in it are holes or pale parts. The model knows, if there is one.
    let mut seen = vec![false; w * h];
    let patches = |seen: &mut Vec<bool>, take: &dyn Fn(usize) -> bool| {
        let mut all = vec![];
        for start in 0..w * h {
            if seen[start] || !take(start) {
                continue;
            }
            seen[start] = true;
            let mut patch = vec![start];
            let mut k = 0;
            while k < patch.len() {
                for j in around(patch[k]) {
                    if !seen[j] && take(j) {
                        seen[j] = true;
                        patch.push(j);
                    }
                }
                k += 1;
            }
            all.push(patch);
        }
        all
    };
    let holes = patches(&mut seen, &|i| out[i] && fits(i % w, i / w, SAME));
    for patch in holes.into_iter().filter(|p| p.len() * 2000 > w * h) {
        if model.is_none_or(|m| patch.iter().filter(|i| m.fill[**i]).count() * 2 < patch.len()) {
            patch.into_iter().for_each(|i| out[i] = false);
        }
    }
    // Specks are dust.
    let mut seen = vec![false; w * h];
    let parts = patches(&mut seen, &|i| out[i]);
    let most = parts.iter().map(Vec::len).max()?;
    for patch in parts.into_iter().filter(|p| p.len() * 100 < most) {
        patch.into_iter().for_each(|i| out[i] = false);
    }
    Some(Mask { width: w, height: h, fill: out }).filter(|m| m.count() * 500 > w * h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    /// Light falls off across the wall, and a disc with a pale middle and a
    /// ring to look through stands before it.
    fn scene(shift: f64) -> RgbaImage {
        RgbaImage::from_fn(300, 200, |x, y| {
            let g = (245. - f64::from(x) * 0.2 - f64::from(y) * 0.15) as u8;
            let far = (f64::from(x) - 150. - shift).hypot(f64::from(y) - 100.);
            let ring = (f64::from(x) - 150. - shift).hypot(f64::from(y) - 35.);
            let c = if far < 50. { [250, 252, 255] } else if far < 60. || (15. ..22.).contains(&ring) { [120, 60, 30] } else { [g, g, g.saturating_sub(6)] };
            Rgba([c[0], c[1], c[2], 255])
        })
    }
    #[test]
    fn a_thing_on_an_uneven_wall_is_found_with_its_pale_middle_and_its_hole() {
        let m = find(&scene(0.), None).unwrap();
        assert!(m.holds(150, 100) && m.holds(150, 45) && m.holds(131, 35) && !m.holds(150, 35) && !m.holds(20, 180) && !m.holds(280, 20));
    }
    /// What a photograph cuts off is found when the model says where it is.
    #[test]
    fn a_thing_that_leaves_the_frame_is_found_with_a_model() {
        let there = Mask::new(300, 200, |x, y| (x as f64 + 10.).hypot(y as f64 - 100.) < 60. || (15. ..22.).contains(&(x as f64 + 10.).hypot(y as f64 - 35.)));
        let m = find(&scene(-160.), Some(&there)).unwrap();
        assert!(m.holds(0, 100) && m.holds(45, 100) && !m.holds(60, 100));
        assert!(m.overlap(&there) > 0.97, "{}", m.overlap(&there));
        // The frame is not an outline of it.
        let edge: Vec<DVec2> = m.edge().into_iter().filter(|p| p.x < 1. && (p.y - 100.).abs() < 40.).collect();
        assert!(edge.is_empty(), "{edge:?}");
    }
    /// So close that a white wall shows only in the corners.
    #[test]
    fn a_furry_thing_that_fills_the_frame_stands_before_its_white_wall() {
        let photo = RgbaImage::from_fn(300, 300, |x, y| {
            let fur = ((x * 31 + y * 17) * 7919 % 97) as u8;
            let inside = ((f64::from(x) - 150.) / 160.).powi(2) + ((f64::from(y) - 190.) / 185.).powi(2) < 1.;
            Rgba(if inside { [40 + fur, 30 + fur / 2, 20 + fur / 3, 255] } else { [254, 254, 254, 255] })
        });
        let m = find(&photo, None).unwrap();
        assert!(!m.holds(4, 4) && !m.holds(295, 4) && m.holds(150, 150) && m.holds(4, 200) && m.holds(150, 297));
    }
    #[test]
    fn a_busy_picture_has_no_outline() {
        let noise = RgbaImage::from_fn(300, 200, |x, y| {
            let n = (x / 9 * 7919 + y / 9 * 104_729) % 251;
            Rgba([n as u8, (n * 3 % 256) as u8, (n * 7 % 256) as u8, 255])
        });
        assert!(find(&noise, None).is_none());
        assert!(find(&noise, Some(&Mask::new(300, 200, |x, _| x < 100))).is_none());
    }
    #[test]
    fn outlines_a_step_apart_are_a_step_apart() {
        let square = |x0: usize| Mask::new(100, 100, |x, y| (x0..x0 + 40).contains(&x) && (30..70).contains(&y));
        let far = distances(&square(30).edge(), &square(33).edge());
        assert!(far.iter().all(|d| *d <= 3.) && far.contains(&3.), "{far:?}");
        assert!((square(30).overlap(&square(33)) - 37. / 43.).abs() < 1e-9);
    }
}
