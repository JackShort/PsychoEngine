//! A level that was baked before and has changed since. Of every part whose
//! last light is still there a share of the texels is traced in the scene as
//! it is now. Squares where they agree with that light within their noise
//! keep it, and only the others and those beside them are traced as a whole.
//!
//! This asks for the light itself and not for what a change could reach, so
//! it holds for whatever changed: a chair, a color, a lamp or the sky. It is
//! always compared with the truth, so small errors don't add up. But the
//! sample is too coarse for the shadow at the foot of a chair, so squares
//! close to what came or went are traced without asking.
use super::*;
use std::collections::VecDeque;

/// One texel in this many along each side is traced.
const STEP: u32 = 3;
/// A part shows no change below this share of its light.
const LEAST: f32 = 0.03;
/// Sides in texels of the squares that are compared, besides the whole part.
const SQUARES: [u32; 3] = [12, 24, 96];
/// Side of the squares that keep their light or are traced.
const TILE: u32 = 24;

/// How far a change reaches, in lengths of its own diagonal. There it hides
/// less than a twentieth of what a surface sees. No more than so many metres.
const REACH: f32 = 1.5;
const FAR: f32 = 3.;

/// Where something came or went: the lowest and the highest corner.
pub(super) type Box3 = [art::Vec3; 2];
pub(super) fn around(part: &Part) -> Box3 {
    span(part.faces.iter().flat_map(|f| f.corners))
}
fn span(points: impl Iterator<Item = art::Vec3>) -> Box3 {
    points.fold([art::Vec3::INFINITY, art::Vec3::NEG_INFINITY], |[lo, hi], p| [lo.min(p), hi.max(p)])
}
fn distance(a: Box3, b: Box3) -> f32 {
    (a[0] - b[1]).max(b[0] - a[1]).max(art::Vec3::ZERO).length()
}
/// Whether `b` is so close to a change that its light is another.
fn near(b: Box3, change: Box3) -> bool {
    distance(b, change) < ((change[1] - change[0]).length() * REACH).min(FAR)
}
/// How many tiles a part has along each side.
fn tiles(size: [u32; 2]) -> [usize; 2] {
    size.map(|s| s.div_ceil(TILE) as usize)
}
fn tile(at: [u32; 2], size: [u32; 2]) -> usize {
    (at[1] / TILE) as usize * tiles(size)[0] + (at[0] / TILE) as usize
}
/// The tiles of a part that keep the light it had.
pub(super) struct Stays {
    tiles: Vec<bool>,
    words: Vec<u32>,
}
impl Stays {
    /// Those that are neither in `changed` nor beside one of it.
    fn new(changed: &[bool], size: [u32; 2], words: Vec<u32>) -> Self {
        let [w, h] = tiles(size);
        let beside = |i: usize| (i / w).saturating_sub(1)..=(i / w + 1).min(h - 1);
        let along = |i: usize| (i % w).saturating_sub(1)..=(i % w + 1).min(w - 1);
        Self { tiles: (0..w * h).map(|i| !beside(i).any(|y| along(i).any(|x| changed[y * w + x]))).collect(), words }
    }
    fn holds(&self, texel: u32, size: [u32; 2]) -> bool {
        self.tiles[tile([texel % size[0], texel / size[0]], size)]
    }
    /// Leave only the texels to trace, and give the field the light of the
    /// others, so that both meet without a step.
    pub fn open(&self, cover: &mut Cover, field: &mut Field, faces: &[Face]) {
        let (area, layers) = (field.chart.len(), self.words.len() / field.chart.len());
        let normals: BTreeMap<u32, art::Vec3> = faces.iter().map(|f| (f.id, (f.corners[1] - f.corners[0]).cross(f.corners[2] - f.corners[0]).normalize_or_zero())).collect();
        cover.texels.retain(|t| {
            let (i, stays) = (t.index as usize, self.holds(t.index, field.size));
            if stays {
                let v = Field::value(&[0, 1, 2, 3].map(|k| if k < layers { self.words[k * area + i] } else { 0 })[..layers]);
                // Most light comes from the side that is seen.
                let n = normals[&t.spots[0].0];
                let color = [0, 1, 2].map(|k| v[k] + art::Vec3::from_slice(&v[3 + k * 3..]).dot(n).abs());
                (field.known[i], field.value[i], field.bright[i]) = (true, v, brightness(color));
            }
            !stays
        });
    }
    /// Put the light that stays into finished texels, bit for bit.
    pub fn close(&self, words: &mut [u32], size: [u32; 2]) {
        let area = size[0] as usize * size[1] as usize;
        words.iter_mut().enumerate().filter(|(i, _)| self.holds((i % area) as u32, size)).for_each(|(i, w)| *w = self.words[i]);
    }
}

/// A texel traced again.
#[derive(Clone, Copy)]
pub(super) struct Found {
    /// Texels from the corner of the part.
    pub at: [u32; 2],
    /// How much more light than before each color has.
    pub more: [f32; 3],
    /// Brightness before.
    pub was: f32,
    /// How far `more` may be off by chance.
    pub error: f32,
}
struct Look {
    part: Part,
    words: Vec<u32>,
    /// Tiles beside a change, which are traced without asking.
    near: Vec<bool>,
    texels: Vec<cover::Texel>,
    sent: usize,
    back: usize,
    found: Vec<Found>,
}
#[derive(Default)]
pub(super) struct Again {
    left: VecDeque<(Part, Vec<u32>)>,
    open: VecDeque<Look>,
    changes: Vec<Box3>,
    /// Parts with a last light to compare.
    pub asked: usize,
    /// Parts whose light has changed, some with tiles that keep theirs.
    pub changed: Vec<Part>,
    pub kept: usize,
}
impl Again {
    /// Takes the parts that `known` has light of the right size for.
    pub fn new(parts: &mut Vec<Part>, known: &mut BTreeMap<u32, Finished>, changes: Vec<Box3>, layers: usize) -> Self {
        let fits = |p: &Part, f: &Finished| f.size == p.size && f.texels.len() == p.area() as usize * layers;
        let mut out = Self { changes, ..Default::default() };
        for part in std::mem::take(parts) {
            match known.remove(&part.place).filter(|f| fits(&part, f)) {
                Some(f) => out.left.push_back((part, f.texels)),
                None => parts.push(part),
            }
        }
        out.asked = out.left.len();
        out
    }
    /// The tiles of a part that come close to a change.
    fn near(&self, part: &Part, texels: &[cover::Texel]) -> Vec<bool> {
        let [w, h] = tiles(part.size);
        let mut out = vec![false; w * h];
        let changes: Vec<_> = self.changes.iter().filter(|c| near(around(part), **c)).collect();
        if changes.is_empty() {
            return out;
        }
        let faces: BTreeMap<u32, &Face> = part.faces.iter().map(|f| (f.id, f)).collect();
        for t in texels {
            let i = tile([t.index % part.size[0], t.index / part.size[0]], part.size);
            let (id, [u, v]) = t.spots[0];
            let [a, b, c] = faces[&id].corners;
            let p = a + (b - a) * u + (c - a) * v;
            out[i] = out[i] || changes.iter().any(|c| near([p, p], **c));
        }
        out
    }
    pub fn fill(&mut self) -> Vec<(usize, u32, [f32; WORDS * 4])> {
        let mut rows = vec![];
        while rows.len() < BATCH {
            if self.open.back().is_none_or(|l| l.sent == l.texels.len()) {
                let Some((mut part, words)) = self.left.pop_front() else { break };
                let cover = cover::cover(&part.faces, part.size);
                let near = self.near(&part, &cover.texels);
                let few = cover.texels.len() < 256;
                let w = part.size[0];
                let texels = cover.texels.into_iter().filter(|t| !near[tile([t.index % w, t.index / w], part.size)] && (few || (t.index % w % STEP, t.index / w % STEP) == (1, 1))).collect::<Vec<_>>();
                if texels.is_empty() {
                    part.stays = near.contains(&true).then(|| Stays::new(&near, part.size, words));
                    self.changed.push(part);
                    continue;
                }
                self.open.push_back(Look { part, words, near, texels, sent: 0, back: 0, found: vec![] });
            }
            let look = self.open.back_mut().unwrap();
            let to = look.texels.len().min(look.sent + BATCH - rows.len());
            rows.extend(look.texels[look.sent..to].iter().map(|t| (look.part.place as usize, t.index, row(t))));
            look.sent = to;
        }
        rows
    }
    /// What came back for a texel, in the order it was handed out.
    pub fn take(&mut self, place: usize, texel: u32, sums: &[f32], samples: u32) {
        let look = self.open.iter_mut().find(|l| l.part.place as usize == place).unwrap();
        look.back += 1;
        let n = sums[3];
        if inside(n, samples, sums[7]) {
            return;
        }
        let w = look.part.size[0];
        let area = look.part.area() as usize;
        let was = even(|k| look.words[k * area + texel as usize], look.words.len() / area);
        let bright = sums[7] / n;
        let spread = (sums[11] / n - bright * bright).max(0.) / (n - 1.);
        let was_bright = brightness(was);
        look.found.push(Found {
            at: [texel % w, texel / w],
            more: [0, 1, 2].map(|k| sums[k] / n - was[k]),
            was: was_bright,
            error: spread.sqrt() * (was_bright / bright.max(1e-12)).clamp(0.5, 2.),
        });
    }
    /// Decide about all parts that have come back whole.
    pub fn settle(&mut self, layers: usize) -> Vec<Finished> {
        let mut out = vec![];
        while self.open.front().is_some_and(|l| l.back == l.texels.len()) {
            let mut look = self.open.pop_front().unwrap();
            let mut other = changed(&look.found, look.part.size);
            other.iter_mut().zip(&look.near).for_each(|(o, n)| *o |= n);
            if other.contains(&true) {
                look.part.stays = Some(Stays::new(&other, look.part.size, look.words));
                self.changed.push(look.part);
            } else {
                self.kept += 1;
                debug_assert_eq!(look.words.len(), look.part.area() as usize * layers);
                out.push(Finished { place: look.part.place, size: look.part.size, texels: look.words });
            }
        }
        out
    }
}
pub(super) fn brightness(c: [f32; 3]) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}
/// The part of a stored texel's light that is the same for all normals.
fn even(word: impl Fn(usize) -> u32, layers: usize) -> [f32; 3] {
    let v = Field::value(&[0, 1, 2, 3].map(|k| if k < layers { word(k) } else { 0 })[..layers]);
    [v[0], v[1], v[2]]
}
/// Greater, or not a number: light that can't be compared is traced again.
fn beyond(value: f32, most: f32) -> bool {
    value.is_nan() || most.is_nan() || value > most
}
/// The tiles where light is another than before: in the mean over squares of
/// several sizes, or clearly in a few texels close together.
pub(super) fn changed(found: &[Found], size: [u32; 2]) -> Vec<bool> {
    let mut out = vec![false; tiles(size).iter().product()];
    let usual = found.iter().map(|f| f.was).sum::<f32>() / found.len().max(1) as f32;
    let whole = size[0].max(size[1]).max(1);
    for side in SQUARES.into_iter().filter(|s| *s < whole).chain([whole]) {
        let mut squares = BTreeMap::<[u32; 2], Vec<&Found>>::new();
        // What a smaller square has shown says nothing about the rest.
        found.iter().filter(|f| !out[tile(f.at, size)]).for_each(|f| squares.entry(f.at.map(|v| v / side)).or_default().push(f));
        let other = squares.values().filter(|s| {
            let n = s.len() as f32;
            // A floor can lie in a dark room and in the sun before its door,
            // so each square is measured by itself.
            let floor = LEAST * (s.iter().map(|f| f.was).sum::<f32>() / n + 0.01 * usual);
            let chance = s.iter().map(|f| f.error * f.error).sum::<f32>() / (n * n);
            let apart = |k: usize| {
                let mean = s.iter().map(|f| f.more[k]).sum::<f32>() / n;
                let spread = s.iter().map(|f| (f.more[k] - mean).powi(2)).sum::<f32>() / (n - 1.).max(1.) / n;
                s.len() >= 8 && beyond(mean.abs(), floor.max(6. * spread.max(chance).sqrt()))
            };
            let single = |f: &&&Found| f.more.iter().any(|m| beyond(m.abs(), 6. * f.error + 0.15 * (f.was + 0.01 * usual)));
            (0..3).any(apart) || side == SQUARES[0].min(whole) && s.iter().filter(single).count() >= 3
        });
        other.flatten().for_each(|f| out[tile(f.at, size)] = true);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A wall of 90 by 90 texels, a ninth of them traced with noise.
    fn wall(light: impl Fn(u32, u32) -> f32) -> bool {
        let mut seed = 7u32;
        let mut chance = || {
            (0..12).map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed as f32 / u32::MAX as f32
            }).sum::<f32>() - 6.
        };
        let found: Vec<_> = (0..900).map(|i| [i % 30 * 3 + 1, i / 30 * 3 + 1]).map(|at| Found { at, more: [light(at[0], at[1]) - 1. + 0.12 * chance(); 3], was: 1., error: 0.12 }).collect();
        changed(&found, [90, 90]).contains(&true)
    }
    #[test]
    fn only_tiles_beside_a_change_are_traced() {
        let found: Vec<_> = (0..1600).map(|i| [i % 40 * 3 + 1, i / 40 * 3 + 1]).map(|at| Found { at, more: [if at[0] < 24 && at[1] < 24 { -0.5 } else { 0. }; 3], was: 1., error: 0.01 }).collect();
        let size = [120, 120];
        let other = changed(&found, size);
        assert_eq!(other.iter().filter(|o| **o).count(), 1);
        let stays = Stays::new(&other, size, (0..14400).collect());
        assert_eq!(stays.tiles.iter().filter(|s| !**s).count(), 4);
        let mut words = vec![u32::MAX; 14400];
        stays.close(&mut words, size);
        assert_eq!((words[0], words[47], words[48], words[48 * 120]), (u32::MAX, u32::MAX, 48, 48 * 120));
    }
    #[test]
    fn a_wall_keeps_its_light_until_it_changes() {
        assert!(!wall(|_, _| 1.));
        assert!(!wall(|_, _| 1.01));
        assert!(wall(|x, y| if x < 40 && y < 40 { f32::NAN } else { 1. }), "a hole is no agreement");
        assert!(wall(|_, _| 0.95), "all of it is a little darker");
        assert!(wall(|x, _| if x < 24 { 0.8 } else { 1. }), "one side is darker");
        assert!(wall(|x, y| if x.abs_diff(40) < 5 && y.abs_diff(40) < 5 { 0.1 } else { 1. }), "a stool leaves its shadow");
    }
    #[test]
    fn stored_texels_give_the_even_part_of_their_light() {
        let mut value = [0f32; 12];
        value[..3].copy_from_slice(&[0.8, 0.5, 0.2]);
        value[3..6].copy_from_slice(&[0.1, 0.3, -0.1]);
        value[9..12].copy_from_slice(&[0., 0.05, 0.02]);
        let (words, n) = Field::pack(&value, false);
        let back = even(|k| words[k], n);
        assert!((0..3).all(|k| (back[k] - value[k]).abs() < 0.01), "{back:?}");
        let all = Field::value(&words);
        assert!((0..12).all(|k| (all[k] - value[k]).abs() < 0.01), "{all:?}");
    }
}
