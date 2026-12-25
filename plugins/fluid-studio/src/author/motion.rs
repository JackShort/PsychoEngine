//! How what is seen on one picture of a film moves on to the next. With it a
//! particle moves both pictures toward each other while it fades one into the
//! other, so that fast gas does not show twice.
use super::film::{self, Fire, Plane, Rgb, Scene, Sheet, screen};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Cover, sun, sky and brightness of the fire, as the eye tells them apart.
const CHANNELS: usize = 4;
/// How much alike neighbors move, against how much alike the pictures should
/// look. Of 0.05 to 0.8 it gave the smallest error for an explosion.
const ALIKE: f32 = 0.5;
/// Times that the pictures are moved and compared on each level, and rounds in
/// which neighbors agree each time.
const TIMES: usize = 4;
const ROUNDS: usize = 40;
/// Pixels across the coarsest level, at the least.
const LEAST: usize = 12;

struct Map {
    w: usize,
    h: usize,
    at: Vec<[f32; CHANNELS]>,
}
/// Motion from one picture to the next at each point where a thing is half way
/// there, in shares of the first picture's width and height, right and down.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    w: usize,
    h: usize,
    at: Vec<[f32; 2]>,
}

fn sample<const N: usize>(w: usize, h: usize, at: &[[f32; N]], x: f32, y: f32) -> [f32; N] {
    let (x, y) = (x.clamp(0., (w - 1) as f32), y.clamp(0., (h - 1) as f32));
    let (i, j) = (x as usize, y as usize);
    let (u, v) = (x - i as f32, y - j as f32);
    let (i1, j1) = ((i + 1).min(w - 1), (j + 1).min(h - 1));
    let [a, b, c, d] = [j * w + i, j * w + i1, j1 * w + i, j1 * w + i1].map(|n| &at[n]);
    std::array::from_fn(|k| (a[k] * (1. - u) + b[k] * u) * (1. - v) + (c[k] * (1. - u) + d[k] * u) * v)
}
impl Map {
    fn new(p: &Plane) -> Self {
        let at = p.texels.iter().map(|t| {
            let light = 0.32 * t[3] + 1.07 * t[4] + 0.11 * t[5];
            [t[2], t[0].max(0.).sqrt(), t[1].max(0.).sqrt(), 1.5 * (light / (1. + light)).max(0.).sqrt()]
        });
        Self { w: p.width as usize, h: p.height as usize, at: at.collect() }
    }
    /// The picture as a lens sees it that is `by` times as wide, about `foot`.
    fn through(&self, by: f32, foot: f32) -> Self {
        let (w, h) = (self.w, self.h);
        let at = (0..w * h).map(|i| {
            let [x, y] = turned([(i % w) as f32 + 0.5, (i / w) as f32 + 0.5], w, h, by, foot);
            sample(w, h, &self.at, x - 0.5, y - 0.5)
        });
        Self { w, h, at: at.collect() }
    }
    fn half(&self) -> Self {
        // Smoothed first, or thin things flicker from level to level.
        let (w, h) = (self.w, self.h);
        let smooth = |at: &[[f32; CHANNELS]], dx: usize, dy: usize| -> Vec<[f32; CHANNELS]> {
            (0..w * h).map(|i| {
                let (x, y) = (i % w, i / w);
                let (a, b) = (at[y.saturating_sub(dy) * w + x.saturating_sub(dx)], at[(y + dy).min(h - 1) * w + (x + dx).min(w - 1)]);
                std::array::from_fn(|k| 0.25 * (a[k] + b[k]) + 0.5 * at[i][k])
            }).collect()
        };
        let s = smooth(&smooth(&self.at, 1, 0), 0, 1);
        let (to_w, to_h) = ((w / 2).max(1), (h / 2).max(1));
        Self { w: to_w, h: to_h, at: (0..to_w * to_h).map(|i| sample(w, h, &s, (i % to_w) as f32 * 2. + 0.5, (i / to_w) as f32 * 2. + 0.5)).collect() }
    }
}
/// A point of a picture, in pixels, on that of a lens `by` times as wide.
fn turned([x, y]: [f32; 2], w: usize, h: usize, by: f32, foot: f32) -> [f32; 2] {
    let (cx, cy) = (w as f32 * 0.5, h as f32 * (1. - foot));
    [(x - cx) * by + cx, (y - cy) * by + cy]
}

/// Moved half way from either side the two should look the same, and neighbors
/// should move alike (Horn and Schunck 1981), found from coarse to fine.
fn follow(a: Map, b: Map) -> Field {
    let mut levels = vec![(a, b)];
    while let Some((a, b)) = levels.last().filter(|(a, _)| a.w.min(a.h) >= 2 * LEAST) {
        let next = (a.half(), b.half());
        levels.push(next);
    }
    let mut out = Field::default();
    for (a, b) in levels.iter().rev() {
        let (w, h) = (a.w, a.h);
        let size = [w as f32, h as f32];
        // In pixels of this level.
        let mut v: Vec<[f32; 2]> = (0..w * h).map(|i| if out.at.is_empty() { [0.; 2] } else {
            let s = out.get([((i % w) as f32 + 0.5) / size[0], ((i / w) as f32 + 0.5) / size[1]]);
            [s[0] * size[0], s[1] * size[1]]
        }).collect();
        for _ in 0..TIMES {
            let moved = |m: &Map, by: f32| -> Vec<[f32; CHANNELS]> { (0..w * h).map(|i| sample(w, h, &m.at, (i % w) as f32 + by * v[i][0], (i / w) as f32 + by * v[i][1])).collect() };
            let (from, to) = (moved(a, -0.5), moved(b, 0.5));
            let near = |i: usize| {
                let (x, y) = (i % w, i / w);
                [y * w + x.saturating_sub(1), y * w + (x + 1).min(w - 1), y.saturating_sub(1) * w + x, (y + 1).min(h - 1) * w + x]
            };
            let slopes: Vec<[f32; 5]> = (0..w * h).map(|i| {
                let [l, r, t, d] = near(i);
                (0..CHANNELS).fold([0.; 5], |o, k| {
                    let x = 0.25 * (from[r][k] - from[l][k] + to[r][k] - to[l][k]);
                    let y = 0.25 * (from[d][k] - from[t][k] + to[d][k] - to[t][k]);
                    let rest = to[i][k] - from[i][k] - x * v[i][0] - y * v[i][1];
                    [o[0] + x * x, o[1] + x * y, o[2] + y * y, o[3] + x * rest, o[4] + y * rest]
                })
            }).collect();
            let m = ALIKE * ALIKE;
            for i in (0..ROUNDS).flat_map(|_| 0..w * h) {
                let mean: [f32; 2] = std::array::from_fn(|k| near(i).iter().map(|n| v[*n][k]).sum::<f32>() * 0.25);
                let [xx, xy, yy, x, y] = slopes[i];
                let (p, q) = (m * mean[0] - x, m * mean[1] - y);
                let all = (xx + m) * (yy + m) - xy * xy;
                let to = [((yy + m) * p - xy * q) / all, ((xx + m) * q - xy * p) / all];
                // A little farther than needed gets there sooner.
                (0..2).for_each(|k| v[i][k] += 1.6 * (to[k] - v[i][k]));
            }
        }
        out = Field { w, h, at: v.into_iter().map(|v| [v[0] / size[0], v[1] / size[1]]).collect() };
    }
    out
}
/// The motion for each pair of pictures. `share` is how much of the full width
/// a picture shows.
pub fn between(planes: &[Plane], pairs: &[(usize, usize)], foot: f32, share: impl Fn(usize) -> f32 + Sync) -> Vec<Field> {
    // Motion is smooth, so half the pixels are enough.
    let maps: Vec<Map> = planes.iter().map(|p| Map::new(p).half()).collect();
    let (next, mut out) = (AtomicUsize::new(0), vec![Field::default(); pairs.len()]);
    let work = || {
        let mut done = vec![];
        while let Some((n, (a, b))) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|n| pairs.get(n).map(|p| (n, *p))) {
            done.push((n, follow(maps[a].through(1., foot), maps[b].through(share(a) / share(b), foot))));
        }
        done
    };
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get().min(8))).map(|_| s.spawn(work)).collect();
        threads.into_iter().filter_map(|t| t.join().ok()).flatten().for_each(|(n, f)| out[n] = f);
    });
    out
}
impl Field {
    /// At a point in shares of the picture.
    fn get(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        sample(self.w, self.h, &self.at, x * self.w as f32 - 0.5, y * self.h as f32 - 0.5)
    }
    pub fn sound(&self) -> bool {
        !self.at.is_empty() && self.at.iter().flatten().all(|x| x.is_finite())
    }
}
/// The farthest that anything moves, which a full texel stands for.
pub fn farthest(fields: &[Field]) -> f32 {
    let far = fields.iter().flat_map(|f| &f.at).flatten().fold(0f32, |a, b| a.max(b.abs()));
    // Four digits in the project are enough.
    ((far * 1e4).ceil() / 1e4).clamp(1e-4, 1.)
}
/// The fields as the red and green of a sheet of these cells. 128 is no motion.
pub fn texels(fields: &[Field], columns: u32, [w, h]: [u32; 2], edge: u32, farthest: f32) -> Vec<u8> {
    let mut out = [128, 128, 255, 255].repeat((edge * edge) as usize);
    for (n, f) in fields.iter().enumerate() {
        let (x0, y0) = (n as u32 % columns * w, n as u32 / columns * h);
        for i in 0..w * h {
            let m = f.get([((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32]);
            let at = 4 * ((y0 + i / w) * edge + x0 + i % w) as usize;
            (0..2).for_each(|k| out[at + k] = (128. + 127. * (m[k] / farthest).clamp(-1., 1.)).round() as u8);
        }
    }
    out
}

/// A picture that a particle shows between two of the sheet.
pub struct Blend<'a> {
    pub sheet: &'a Sheet,
    pub grid: [u32; 2],
    pub fire: &'a Fire,
    pub smoke: Rgb,
    pub foot: f32,
}
impl Blend<'_> {
    /// The share `part` of the way from picture `a` to `b`, through a lens that shows as much as
    /// that of the picture between them. `shares` are those of the three.
    /// What particle_sheets.wgsl does, on bytes of the screen.
    fn under_way(&self, [a, b]: [usize; 2], part: f32, shares: [f32; 3], field: Option<&Field>) -> Vec<[u8; 3]> {
        let [w, h] = [self.sheet.edge / self.grid[0], self.sheet.edge / self.grid[1]].map(|x| x as usize);
        let [first, middle, last] = shares;
        let look = |n: usize, p: [f32; 2]| -> [f32; 5] {
            let (x0, y0) = (n % self.grid[0] as usize * w, n / self.grid[0] as usize * h);
            let (x, y) = ((p[0] - 0.5).clamp(0., (w - 1) as f32), (p[1] - 0.5).clamp(0., (h - 1) as f32));
            let (i, j) = (x as usize, y as usize);
            let (u, v) = (x - i as f32, y - j as f32);
            let mut sum = [0f32; 5];
            for (i, j, weight) in [(i, j, (1. - u) * (1. - v)), (i + 1, j, u * (1. - v)), (i, j + 1, (1. - u) * v), (i + 1, j + 1, u * v)] {
                let at = (y0 + j.min(h - 1)) * self.sheet.edge as usize + x0 + i.min(w - 1);
                let c = &self.sheet.rgba[4 * at..4 * at + 4];
                for (s, c) in sum.iter_mut().zip([c[0], c[2], c[3], self.sheet.heat[at], self.sheet.bright[at]]) {
                    *s += weight * f32::from(c) / 255.;
                }
            }
            [sum[0] * sum[0], sum[1] * sum[1], sum[2], sum[3], sum[4]]
        };
        (0..w * h).map(|i| {
            let p = [(i % w) as f32 + 0.5, (i / w) as f32 + 0.5];
            let (mut at, mut to) = (turned(p, w, h, middle / first, self.foot), turned(p, w, h, middle / last, self.foot));
            if let Some(f) = field {
                let m = f.get([at[0] / w as f32, at[1] / h as f32]);
                for (k, size) in [w as f32, h as f32].into_iter().enumerate() {
                    at[k] -= part * m[k] * size;
                    to[k] += (1. - part) * m[k] * size * first / last;
                }
            }
            let (x, y) = (look(a, at), look(b, to));
            let t: [f32; 5] = std::array::from_fn(|k| x[k] + part * (y[k] - x[k]));
            screen(Scene::DAY.show(t[0], t[1], t[2], self.fire.glow(t[3]).map(|x| x * film::share(t[4])), self.smoke))
        }).collect()
    }
    /// How far pictures blended from their two neighbors are from the drawn
    /// ones, in steps of 255: faded only, and moved too. `frames` are their
    /// moments, as those of an eased film are not evenly apart.
    pub fn errors(&self, planes: &[Plane], frames: &[u32], looped: bool, share: impl Fn(usize) -> f32 + Sync) -> [f32; 2] {
        let count = planes.len();
        let pairs: Vec<(usize, usize)> = if looped { (1..count).step_by(2).map(|i| (i - 1, (i + 1) % count)).collect() } else { (1..count.max(1) - 1).step_by(2).map(|i| (i - 1, i + 1)).collect() };
        let fields = between(planes, &pairs, self.foot, &share);
        let mut out = [0f32; 2];
        for ((a, b), f) in pairs.iter().zip(&fields) {
            let [first, middle, last] = [*a, a + 1, *b].map(|i| frames[i] as f32);
            let part = if last > first { (middle - first) / (last - first) } else { 0.5 };
            let drawn = self.under_way([a + 1; 2], 0., [share(a + 1); 3], None);
            for (sum, field) in out.iter_mut().zip([None, Some(f)]) {
                let seen = self.under_way([*a, *b], part, [share(*a), share(a + 1), share(*b)], field);
                let apart: u64 = seen.iter().flatten().zip(drawn.iter().flatten()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
                *sum += apart as f32 / (3 * drawn.len() * pairs.len()) as f32;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A round cloud with a hot middle.
    fn cloud(x0: f32, y0: f32) -> Plane {
        let texels = (0..96 * 96).map(|i| {
            let (x, y) = ((i % 96) as f32 / 96. - x0, (i / 96) as f32 / 96. - y0);
            let g = (-(x * x + 1.7 * y * y) / 0.006).exp();
            [0.5 * g, 0.3 * g, g, 2. * g * g, 0.8 * g * g, 0.1 * g * g]
        });
        Plane { width: 96, height: 96, texels: texels.collect() }
    }
    fn clouds() -> Vec<Plane> {
        vec![cloud(0.4, 0.5), cloud(0.46, 0.47), cloud(0.52, 0.44)]
    }
    #[test]
    fn a_cloud_is_followed_and_shows_once_on_its_way() {
        let planes = clouds();
        let f = &between(&planes, &[(0, 2)], 0.5, |_| 1.)[0];
        let [x, y] = f.get([0.46, 0.47]);
        assert!(f.sound() && (x - 0.12).abs() < 0.015 && (y + 0.06).abs() < 0.015, "{x} {y}");
        let fire = Fire::fit(&planes);
        let mut four = planes;
        four.push(four[2].cut([0., 0., 1., 1.], 96, 96));
        let sheet = Sheet::new(&four, 2, &fire);
        let blend = Blend { sheet: &sheet, grid: [2, 2], fire: &fire, smoke: [0.3; 3], foot: 0.5 };
        let [faded, moved] = blend.errors(&four[..3], &[0, 1, 2], false, |_| 1.);
        assert!(faded > 1. && moved < 0.35 * faded, "{faded} {moved}");
        // An eased film: the middle picture is a quarter of the way.
        let [from, near, to] = [cloud(0.4, 0.5), cloud(0.43, 0.485), cloud(0.52, 0.44)];
        let eased = [from, near, to.cut([0., 0., 1., 1.], 96, 96), to];
        let sheet = Sheet::new(&eased, 2, &fire);
        let blend = Blend { sheet: &sheet, ..blend };
        let [[_, right], [_, wrong]] = [[0, 1, 4], [0, 2, 4]].map(|frames| blend.errors(&eased[..3], &frames, false, |_| 1.));
        assert!(right < 0.5 * wrong, "{right} {wrong}");
        // A lens that widens moves nothing by itself.
        let still = &between(&[four[1].cut([0.25, 0.25, 0.75, 0.75], 96, 96), four[1].cut([0., 0., 1., 1.], 96, 96)], &[(0, 1)], 0.5, |i| [0.5, 1.][i])[0];
        assert!(farthest(std::slice::from_ref(still)) < 0.02, "{}", farthest(std::slice::from_ref(still)));
    }
    #[test]
    fn a_full_texel_is_the_farthest_motion() {
        let field = |v: [f32; 2]| Field { w: 1, h: 1, at: vec![v] };
        let fields = [field([0.1, 0.]), field([-0.05, 0.02])];
        let far = farthest(&fields);
        assert!((far - 0.1).abs() < 2e-4);
        let t = texels(&fields, 2, [2, 4], 4, far);
        assert_eq!((&t[..4], &t[8..12]), (&[255, 128, 255, 255][..], &[65, 153, 255, 255][..]));
    }
}
