//! What a mesh covers when it is seen from afar, and what of it can be seen.
use crate::kernel::{mesh::Mesh, solid::Bounds};
use glam::{DVec2, DVec3};
use rayon::prelude::*;

/// Pixels along a side.
pub const SIDE: usize = 512;
const NONE: f32 = f32::MIN;
const NOTHING: u32 = u32::MAX;

/// The names of the views and the direction each looks along.
pub fn views() -> Vec<(&'static str, DVec3)> {
    [
        ("front", [0., 0., 1.]),
        ("side", [1., 0., 0.]),
        ("top", [0., -1., 0.]),
        ("front right", [-1., -0.6, 1.]),
        ("front left", [1., -0.6, 1.]),
        ("front right, from below", [-1., 0.6, 1.]),
        ("front left, from below", [1., 0.6, 1.]),
    ]
    .map(|(n, d)| (n, DVec3::from(d).normalize()))
    .to_vec()
}

/// A square picture without perspective.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    right: DVec3,
    up: DVec3,
    ahead: DVec3,
    middle: DVec3,
    /// Pixels for a metre.
    pub scale: f64,
}
impl Window {
    /// Shows a sphere around the bounds, so every view has the same scale.
    pub fn new(ahead: DVec3, bounds: Bounds) -> Self {
        let right = ahead.cross(if ahead.y.abs() > 0.99 { DVec3::NEG_Z } else { DVec3::Y }).normalize();
        let size = bounds.size().length().max(1e-6);
        Self { right, up: right.cross(ahead), ahead, middle: bounds.center(), scale: (SIDE - 4) as f64 / size }
    }
    /// The place in the picture, and how near it is.
    fn see(&self, p: DVec3) -> (DVec2, f64) {
        let d = (p - self.middle) * self.scale;
        (DVec2::new(d.dot(self.right), -d.dot(self.up)) + SIDE as f64 / 2., -d.dot(self.ahead))
    }
}

/// How near the surface is in every pixel, seen from both ends.
pub struct Cover {
    window: Window,
    near: Vec<f32>,
    /// From the other end, with the sign turned, so larger is nearer there.
    far: Vec<f32>,
    /// Every pixel that the mesh touches, also where it is too thin to cover the
    /// middle of one.
    touched: Vec<bool>,
    /// The triangle that a player shows from either end, which is the nearest
    /// one that turns its outer side there. With false, no triangle does.
    shown: [Vec<(u32, bool)>; 2],
    /// How near that outer side is, from either end.
    outer: [Vec<f32>; 2],
}
impl Cover {
    pub fn new(mesh: &Mesh, window: Window) -> Self {
        let empty = || vec![NONE; SIDE * SIDE];
        let mut out = Self { window, near: empty(), far: empty(), shown: [(); 2].map(|_| vec![(NOTHING, true); SIDE * SIDE]), outer: [empty(), empty()], touched: vec![false; SIDE * SIDE] };
        let seen: Vec<(DVec2, f64)> = mesh.positions.iter().map(|p| window.see(p.as_dvec3())).collect();
        for (k, t) in mesh.triangles.iter().enumerate() {
            let [a, b, c] = t.map(|i| seen[i as usize]);
            for (p, q) in [(a.0, b.0), (b.0, c.0), (c.0, a.0)] {
                let steps = (p.distance(q) * 2.).ceil().max(1.) as usize;
                for k in 0..=steps {
                    let at = p.lerp(q, k as f64 / steps as f64);
                    let [x, y] = [at.x, at.y].map(|x| (x.max(0.) as usize).min(SIDE - 1));
                    out.touched[y * SIDE + x] = true;
                }
            }
            let area = (b.0 - a.0).perp_dot(c.0 - a.0);
            if area.abs() < 1e-9 {
                continue;
            }
            let front = mesh.cross(k).dot(window.ahead) < 0.;
            let (lo, hi) = (a.0.min(b.0).min(c.0), a.0.max(b.0).max(c.0));
            let pixel = |x: f64| (x.max(0.) as usize).min(SIDE - 1);
            for y in pixel((lo.y - 0.5).ceil())..=pixel(hi.y - 0.5) {
                for x in pixel((lo.x - 0.5).ceil())..=pixel(hi.x - 0.5) {
                    let p = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                    let u = (b.0 - p).perp_dot(c.0 - p) / area;
                    let v = (c.0 - p).perp_dot(a.0 - p) / area;
                    let w = 1. - u - v;
                    if u >= 0. && v >= 0. && w >= 0. {
                        let depth = (a.1 * u + b.1 * v + c.1 * w) as f32;
                        let i = y * SIDE + x;
                        out.near[i] = out.near[i].max(depth);
                        out.far[i] = out.far[i].max(-depth);
                        let end = usize::from(!front);
                        let (depth, shown) = (if front { depth } else { -depth }, &mut out.shown);
                        if depth > out.outer[end][i] {
                            out.outer[end][i] = depth;
                            shown[end][i] = (k as u32, true);
                        }
                        if !shown[1 - end][i].1 || shown[1 - end][i].0 == NOTHING {
                            shown[1 - end][i] = (k as u32, false);
                        }
                    }
                }
            }
        }
        out
    }
    fn covered(&self) -> Vec<bool> {
        self.near.iter().map(|&d| d != NONE).collect()
    }
    /// The place that shows in a pixel from one end.
    fn place(&self, end: usize, i: usize) -> DVec3 {
        let w = &self.window;
        let at = DVec2::new((i % SIDE) as f64 + 0.5, (i / SIDE) as f64 + 0.5) - SIDE as f64 / 2.;
        let near = f64::from(self.outer[end][i]) * if end == 0 { 1. } else { -1. };
        w.middle + (w.right * at.x - w.up * at.y - w.ahead * near) / w.scale
    }
    /// Whether nothing stands in front of a point, from one end or the other.
    pub fn shows(&self, p: DVec3) -> bool {
        const SLACK: f32 = 3.;
        let (at, depth) = self.window.see(p);
        let (x, y) = ((at.x as usize).min(SIDE - 1), (at.y as usize).min(SIDE - 1));
        let i = y * SIDE + x;
        depth as f32 + SLACK >= self.near[i] || SLACK - depth as f32 >= self.far[i]
    }
}

/// What the pixels of two pictures from one side show, by a number for each
/// triangle: metres from every pixel to the nearest one that shows the same in
/// the other picture. `most` is for what the other does not show at all.
pub fn wander(a: &Cover, b: &Cover, of: [&(dyn Fn(u32, bool) -> u32 + Sync); 2], most: f64) -> Vec<f32> {
    let one = |end: usize| {
        let read = |c: &Cover, of: &(dyn Fn(u32, bool) -> u32 + Sync)| -> Vec<u32> { c.shown[end].iter().map(|&(t, out)| if t == NOTHING { NOTHING } else { of(t, out) }).collect() };
        let (x, y) = (read(a, of[0]), read(b, of[1]));
        let mut out = vec![];
        for (from, to) in [(&x, &y), (&y, &x)] {
            out.extend(from.iter().zip(to).filter(|(f, t)| f == t && **f != NOTHING).map(|_| 0f32));
            let mut odd: Vec<(u32, usize)> = from.iter().zip(to).enumerate().filter(|(_, (f, t))| f != t && **f != NOTHING).map(|(i, (f, _))| (*f, i)).collect();
            odd.sort_unstable();
            for odd in odd.chunk_by(|a, b| a.0 == b.0) {
                let same: Vec<bool> = to.iter().map(|&t| t == odd[0].0).collect();
                let away = Away::new(&same);
                // The edge of a pixel may fall on either side.
                let metres = |d: f64| ((d.sqrt() - 1.).max(0.) / a.window.scale).min(most) as f32;
                out.par_extend(odd.par_iter().map(|&(_, i)| metres(away.at(i))));
            }
        }
        out
    };
    [0, 1].into_iter().flat_map(one).collect()
}
impl Cover {
    /// The triangles that show, one for each pixel from each end, and whether
    /// their outer side does.
    pub fn shown(&self) -> impl Iterator<Item = (u32, bool)> + '_ {
        self.shown.iter().flatten().copied().filter(|s| s.0 != NOTHING)
    }
}

/// Two outlines from one side.
#[derive(Clone, Copy, Debug)]
pub struct Match {
    /// Shared area over the area of either.
    pub overlap: f64,
    /// How far, in metres, the furthest covered place of one is from the
    /// outline of the other.
    pub off: f64,
    /// The width in metres of the widest bar that only the first one has. Zero
    /// if it is no wider than a pixel.
    pub lost: f64,
}
pub fn compare(a: &Cover, b: &Cover) -> Match {
    let (x, y) = (a.covered(), b.covered());
    let count = |f: &dyn Fn(bool, bool) -> bool| x.iter().zip(&y).filter(|(a, b)| f(**a, **b)).count() as f64;
    let either = count(&|a, b| a || b);
    // A wire may cover the middle of a pixel in one and of none in the other,
    // so it is enough that both touch it.
    let furthest = |from: &[bool], to: &[bool], touched: &[bool]| {
        let lost: Vec<usize> = (0..from.len()).filter(|&i| from[i] && !to[i]).collect();
        if lost.is_empty() {
            return 0.;
        }
        let whole: Vec<bool> = to.iter().zip(touched).map(|(a, b)| *a || *b).collect();
        let away = Away::new(&whole);
        lost.into_iter().map(|i| away.at(i)).fold(0., f64::max).sqrt()
    };
    // A bar of some pixels that became a wire, or nothing, by its width.
    let thinned = |from: &[bool], to: &[bool]| {
        let lost: Vec<usize> = (0..from.len()).filter(|&i| from[i] && !to[i]).collect();
        if lost.is_empty() {
            return 0.;
        }
        let outside: Vec<bool> = from.iter().map(|f| !f).collect();
        let [covered, outside] = [to, &outside].map(Away::new);
        let one = |i: usize| {
            let deep = outside.at(i);
            // Where a bar only got thinner, what is left is near. And the rim of
            // something wide is no bar: further in it is deeper.
            let ridge = || [1, SIDE - 1, SIDE, SIDE + 1].iter().flat_map(|d| [i.checked_sub(*d), Some(i + d)]).flatten().all(|n| n >= from.len() || !from[n] || outside.at(n) <= deep);
            if deep > 1. && covered.at(i) >= deep && ridge() { 2. * deep.sqrt() - 1. } else { 0. }
        };
        lost.into_iter().map(one).fold(0., f64::max)
    };
    // A pixel on the edge of the outline may fall on either side of it.
    let off = furthest(&x, &y, &b.touched).max(furthest(&y, &x, &a.touched)) - 1.;
    Match { overlap: if either > 0. { count(&|a, b| a && b) / either } else { 1. }, off: off.max(0.) / a.window.scale, lost: thinned(&x, &y) / a.window.scale }
}

/// Metres across the widest gap: a place where one shows its outer side and the
/// other something well behind it, or nothing. An inner side is as good as
/// nothing, since a player does not draw it. A gap is at least twice as deep as
/// it is wide, or else it is a surface that lies a little lower.
pub fn gap(a: &Cover, b: &Cover) -> f64 {
    let one = |(x, y): (&Vec<f32>, &Vec<f32>)| {
        let behind: Vec<f32> = x.iter().zip(y).map(|(x, y)| if *x == NONE { 0. } else if *y == NONE { f32::MAX } else { x - y }).collect();
        let mut widest = 0f64;
        // Pixels.
        for deep in (2..=10).map(|k| f64::from(1 << k)) {
            let whole: Vec<bool> = behind.iter().map(|d| f64::from(*d) < deep).collect();
            if !whole.contains(&false) {
                break;
            }
            let away = Away::new(&whole);
            let half = (0..whole.len()).filter(|&i| !whole[i]).map(|i| away.at(i)).fold(0., f64::max).sqrt();
            // One pixel is the middle, and one may fall on either side.
            widest = widest.max((2. * half - 2.).min(deep / 2.));
        }
        widest
    };
    a.outer.iter().zip(&b.outer).map(one).fold(0., f64::max) / a.window.scale
}

/// Metres across the widest hole through which the second one shows what is
/// hidden in the first, whose colour is that of a dark inside. `under` gets a
/// place and the way it is looked along, and says how far below the outside it
/// lies, if it is hidden. Up to the size at which that is a pixel a level paints
/// it over, so it counts for no more than twice that.
pub fn bared(a: &Cover, b: &Cover, under: &(dyn Fn(DVec3, DVec3) -> Option<f64> + Sync)) -> f64 {
    let one = |end: usize| {
        let (x, y) = (&a.outer[end], &b.outer[end]);
        let way = if end == 0 { a.window.ahead } else { -a.window.ahead };
        let behind: Vec<f32> = (0..x.len()).into_par_iter().map(|i| {
            let deep = if x[i] == NONE || y[i] == NONE { 0. } else { x[i] - y[i] };
            if deep < 1. { return 0. }
            under(b.place(end, i), way).map_or(0., |d| (d * a.window.scale) as f32)
        }).collect();
        let width = |deep: f64| {
            let whole: Vec<bool> = behind.iter().map(|d| f64::from(*d) < deep).collect();
            if !whole.contains(&false) {
                return 0.;
            }
            let away = Away::new(&whole);
            2. * (0..whole.len()).filter(|&i| !whole[i]).map(|i| away.at(i)).fold(0., f64::max).sqrt() - 2.
        };
        // What is deeper is no wider, so the most is where the two meet. Steps
        // of an eighth, up to where the depth is more than any width.
        let steps: Vec<f64> = std::iter::successors(Some(1f64), |d| Some(d * 1.125)).take_while(|d| *d < SIDE as f64).collect();
        let (mut low, mut high, mut widest) = (0, steps.len(), 0f64);
        while low < high {
            let k = (low + high) / 2;
            let wide = width(steps[k]);
            widest = widest.max(wide.min(steps[k] * 2.));
            if wide > steps[k] * 2. { low = k + 1 } else { high = k }
        }
        widest
    };
    one(0).max(one(1)) / a.window.scale
}

/// Squared pixels to the nearest covered one.
struct Away {
    /// From each pixel along its row.
    row: Vec<u32>,
}
/// A row without any. Twice its square still fits.
const FAR: u32 = 1 << 15;
impl Away {
    fn new(covered: &[bool]) -> Self {
        let mut row = vec![FAR; covered.len()];
        for (row, covered) in row.chunks_mut(SIDE).zip(covered.chunks(SIDE)) {
            let mut sweep = |order: &mut dyn Iterator<Item = usize>| {
                let mut far = FAR;
                for x in order {
                    far = if covered[x] { 0 } else { (far + 1).min(FAR) };
                    row[x] = row[x].min(far);
                }
            };
            sweep(&mut (0..SIDE));
            sweep(&mut (0..SIDE).rev());
        }
        Self { row }
    }
    /// From pixel `i`, exact. Only rows that can still be nearer are read, and
    /// two meshes that stand for each other are never far apart.
    fn at(&self, i: usize) -> f64 {
        let (x, y) = (i % SIDE, i / SIDE);
        let mut best = self.row[i] * self.row[i];
        for d in 1..SIDE {
            if (d * d) as u32 >= best {
                break;
            }
            let rows = [y.checked_sub(d), Some(y + d).filter(|y| *y < SIDE)];
            for y in rows.into_iter().flatten() {
                let r = self.row[y * SIDE + x];
                best = best.min(r * r + (d * d) as u32);
            }
        }
        if best >= FAR * FAR { f64::INFINITY } else { f64::from(best) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_covered_pixel_is_found_from_anywhere() {
        let spots = [(3, 5), (100, 80), (101, 80), (500, 11), (260, 509)];
        let mut covered = vec![false; SIDE * SIDE];
        spots.iter().for_each(|&(x, y)| covered[y * SIDE + x] = true);
        let away = Away::new(&covered);
        for i in (0..SIDE * SIDE).step_by(37) {
            let far = |&(x, y): &(usize, usize)| x.abs_diff(i % SIDE).pow(2) + y.abs_diff(i / SIDE).pow(2);
            assert_eq!(away.at(i), spots.iter().map(far).min().unwrap() as f64, "{i}");
        }
        assert_eq!(Away::new(&vec![false; SIDE * SIDE]).at(700), f64::INFINITY);
    }
}
