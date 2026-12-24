//! The finished images, each at every size down to one texel.
use crate::kernel::preview::material::{encode, linear};
use glam::Vec3;
use rayon::prelude::*;
use std::sync::LazyLock;

/// One texel before it is packed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Raw {
    pub color: Vec3,
    pub rough: f32,
    pub metal: f32,
    pub height: f32,
    pub sky: f32,
    pub glow: Vec3,
}
/// What the renderer needs of a texel.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Linear.
    pub color: Vec3,
    pub rough: f32,
    pub metal: f32,
    /// 1 is open.
    pub occlusion: f32,
    /// In the texture's own frame: right, up and out.
    pub normal: Vec3,
    pub glow: Vec3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Color,
    Normal,
    Orm,
    Glow,
}
/// Colour, normal, occlusion with roughness and metal, glow.
type Texel = [[u8; 3]; 4];

#[derive(Clone, Debug)]
pub struct Image {
    /// Largest first, each half as wide as the one before.
    levels: Vec<(usize, Vec<Texel>)>,
    glows: bool,
}

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| linear(i as f32 / 255.)));
const TONES: usize = 1 << 14;
static TONE: LazyLock<Vec<u8>> =
    LazyLock::new(|| (0..=TONES).map(|i| (encode(i as f32 / TONES as f32) * 255.).round() as u8).collect());

fn pack(c: Vec3) -> [u8; 3] {
    c.to_array().map(|x| TONE[(x.clamp(0., 1.) * TONES as f32 + 0.5) as usize])
}
fn unpack(c: [u8; 3]) -> Vec3 {
    Vec3::from_array(c.map(|x| LINEAR[x as usize]))
}
fn byte(x: f32) -> u8 {
    (x.clamp(0., 1.) * 255.).round() as u8
}
fn ratio(c: [u8; 3]) -> Vec3 {
    Vec3::from_array(c.map(|x| f32::from(x) / 255.))
}

/// Go outward from what is `full` until everything is, and tell `fill` of each
/// texel and of those beside it that were full before.
pub fn around(size: usize, full: &mut [bool], mut fill: impl FnMut(usize, &[usize])) {
    let beside = |i: usize| {
        let (x, y) = (i % size, i / size);
        [(x > 0).then(|| i - 1), (x + 1 < size).then(|| i + 1), (y > 0).then(|| i - size), (y + 1 < size).then(|| i + size)].into_iter().flatten()
    };
    let mut rim: Vec<usize> = (0..full.len()).filter(|&i| !full[i] && beside(i).any(|j| full[j])).collect();
    let mut known = full.to_vec();
    rim.iter().for_each(|&i| known[i] = true);
    while !rim.is_empty() {
        for &i in &rim {
            let near: Vec<usize> = beside(i).filter(|&j| full[j]).collect();
            fill(i, &near);
        }
        rim.iter().for_each(|&i| full[i] = true);
        let mut next = vec![];
        for j in rim.iter().flat_map(|&i| beside(i)) {
            if !std::mem::replace(&mut known[j], true) {
                next.push(j);
            }
        }
        rim = next;
    }
}
/// Fill the space between charts with what lies beside it, so that filtering
/// across a rim finds it, and so does a long triangle of a cheap level that
/// cuts across a bay.
pub fn spread(size: usize, list: &mut [[u8; 4]], shown: &dyn Fn(usize) -> bool) {
    let mut full: Vec<bool> = (0..list.len()).map(shown).collect();
    around(size, &mut full, |i, near| {
        let mean = |k: usize| (near.iter().map(|&j| u32::from(list[j][k])).sum::<u32>() / near.len() as u32) as u8;
        list[i] = [0, 1, 2, 3].map(mean);
    });
}
/// A PNG with four channels.
pub fn rgba(size: usize, bytes: &[u8]) -> Vec<u8> {
    write(size, png::ColorType::Rgba, bytes)
}
/// A PNG with three channels.
pub fn rgb(size: usize, bytes: &[u8]) -> Vec<u8> {
    write(size, png::ColorType::Rgb, bytes)
}
fn kind(channels: usize) -> png::ColorType {
    match channels {
        1 => png::ColorType::Grayscale,
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    }
}
/// A PNG with one, three or four channels of eight bits.
pub fn plain(size: usize, channels: usize, bytes: &[u8]) -> Vec<u8> {
    write(size, kind(channels), bytes)
}
/// The same with sixteen bits.
pub fn deep(size: usize, channels: usize, list: &[u16]) -> Vec<u8> {
    let bytes: Vec<u8> = list.iter().flat_map(|x| x.to_be_bytes()).collect();
    encoded(size, kind(channels), png::BitDepth::Sixteen, &bytes)
}
fn write(size: usize, kind: png::ColorType, bytes: &[u8]) -> Vec<u8> {
    encoded(size, kind, png::BitDepth::Eight, bytes)
}
fn encoded(size: usize, kind: png::ColorType, depth: png::BitDepth, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, size as u32, size as u32);
    e.set_color(kind);
    e.set_depth(depth);
    e.set_compression(png::Compression::Fast);
    // Writing to memory cannot fail.
    if let Ok(mut w) = e.write_header() {
        let _ = w.write_image_data(bytes);
    }
    out
}

impl Image {
    pub fn new(size: usize, raw: &[Raw], normals: &[Vec3], shown: &(dyn Fn(usize) -> bool + Sync)) -> Self {
        let first: Vec<Texel> = raw
            .par_iter()
            .zip(normals)
            .map(|(r, n)| {
                let n = (*n * 0.5 + 0.5).to_array().map(byte);
                [pack(r.color), n, [byte(r.sky), byte(r.rough), byte(r.metal)], pack(r.glow)]
            })
            .collect();
        let mut covered: Vec<bool> = (0..size * size).into_par_iter().map(shown).collect();
        let mut levels = vec![(size, first)];
        let mut masks = vec![];
        while levels[levels.len() - 1].0 > 1 {
            let (n, from) = &levels[levels.len() - 1];
            let half = n / 2;
            let (next, mask): (Vec<Texel>, Vec<bool>) = (0..half * half)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = (i % half * 2, i / half * 2);
                    let four = [y * n + x, y * n + x + 1, (y + 1) * n + x, (y + 1) * n + x + 1];
                    let count = four.iter().filter(|&&j| covered[j]).count();
                    if count == 0 {
                        return (Texel::default(), false);
                    }
                    let mean = |f: &dyn Fn(&Texel) -> Vec3| {
                        four.iter().filter(|&&j| covered[j]).map(|&j| f(&from[j])).sum::<Vec3>() / count as f32
                    };
                    let color = pack(mean(&|t| unpack(t[0])));
                    let normal = mean(&|t| ratio(t[1]) * 2. - 1.).normalize_or(Vec3::Z);
                    let orm = mean(&|t| ratio(t[2])).to_array().map(byte);
                    let glow = pack(mean(&|t| unpack(t[3])));
                    ([color, (normal * 0.5 + 0.5).to_array().map(byte), orm, glow], true)
                })
                .unzip();
            masks.push(std::mem::replace(&mut covered, mask));
            levels.push((half, next));
        }
        // Fill the space between charts from the coarser image, so filtering
        // across a rim finds the colours beside it.
        for k in (0..masks.len()).rev() {
            let (fine, coarse) = levels.split_at_mut(k + 1);
            let ((n, fine), (half, coarse)) = (&mut fine[k], &coarse[0]);
            let (n, mask) = (*n, &masks[k]);
            fine.par_iter_mut().enumerate().filter(|(i, _)| !mask[*i]).for_each(|(i, t)| {
                *t = coarse[i / n / 2 * half + i % n / 2];
            });
        }
        let glows = raw.par_iter().any(|r| r.glow != Vec3::ZERO);
        Self { levels, glows }
    }
    pub fn size(&self) -> usize {
        self.levels[0].0
    }
    pub fn glows(&self) -> bool {
        self.glows
    }
    /// The average colour, linear.
    pub fn mean(&self) -> Vec3 {
        unpack(self.levels[self.levels.len() - 1].1[0][0])
    }
    pub fn sample(&self, uv: [f32; 2], width: f32) -> Sample {
        self.look(uv, width, false)
    }
    /// The same, of an image that repeats.
    pub fn again(&self, uv: [f32; 2], width: f32) -> Sample {
        self.look(uv, width, true)
    }
    fn look(&self, uv: [f32; 2], width: f32, turns: bool) -> Sample {
        let last = self.levels.len() - 1;
        let level = libm::log2f(width.max(1.)).min(last as f32);
        let k = level as usize;
        let a = self.level(k, uv, turns);
        let t = level - k as f32;
        let [color, normal, orm, glow] = if t < 0.02 || k == last {
            a
        } else {
            let b = self.level(k + 1, uv, turns);
            [0, 1, 2, 3].map(|i| a[i].lerp(b[i], t))
        };
        Sample { color, rough: orm.y, metal: orm.z, occlusion: orm.x, normal: normal.normalize_or(Vec3::Z), glow }
    }
    fn level(&self, k: usize, uv: [f32; 2], turns: bool) -> [Vec3; 4] {
        let (n, list) = &self.levels[k];
        let most = *n as i32 - 1;
        let [x, y] = uv.map(|x| x * *n as f32 - 0.5);
        let (i, j) = (x.floor(), y.floor());
        let (u, v) = (x - i, y - j);
        let mut out = [Vec3::ZERO; 4];
        for (dx, dy, w) in [(0, 0, (1. - u) * (1. - v)), (1, 0, u * (1. - v)), (0, 1, (1. - u) * v), (1, 1, u * v)] {
            let on = |i: i32| if turns { i.rem_euclid(most + 1) } else { i.clamp(0, most) } as usize;
            let at = on(j as i32 + dy) * n + on(i as i32 + dx);
            let t = &list[at];
            out[0] += unpack(t[0]) * w;
            out[1] += (ratio(t[1]) * 2. - 1.) * w;
            out[2] += ratio(t[2]) * w;
            out[3] += unpack(t[3]) * w;
        }
        out
    }
    /// How much metal texel `i` of the largest image shows.
    pub fn metal(&self, i: usize) -> f32 {
        f32::from(self.levels[0].1[i][2][2]) / 255.
    }
    pub fn png(&self, look: Look) -> Vec<u8> {
        let (n, list) = &self.levels[0];
        let bytes: Vec<u8> = list.iter().flat_map(|t| t[look as usize]).collect();
        write(*n, png::ColorType::Rgb, &bytes)
    }
}
