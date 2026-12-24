//! Baked light as a level carries it: an atlas, where each placed part lies in
//! it, and a second texture coordinate for the meshes that use it. All of it
//! sits in one geometry page, and a level without a bake has none.
//! See docs/baked-light.md.
use serde::{Deserialize, Serialize};

const MAGIC: u32 = 0x4c42_5031;
/// Steps of a stored coordinate in one texel.
pub const STEPS: u32 = 16;
/// A coordinate pair of what has no light of its own in a lit mesh.
pub const NOWHERE: u32 = u32::MAX;
/// The largest atlas side and page count that a place can name.
pub const MAX_EDGE: u32 = 1 << 14;
pub const MAX_PAGES: u32 = 15;
/// Words of a probe of the air: `Probe` in the renderer's light.wgsl.
pub const PROBE: usize = 16;
pub const MAX_PROBES: usize = 1 << 17;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Light {
    /// The geometry page that holds coordinates and light.
    pub page: u32,
    /// Texels of one atlas page, and the number of pages.
    pub size: [u32; 2],
    pub pages: u32,
    /// Array layers for one atlas page. 0 while there is room and no light.
    pub layers: u32,
    /// The vertices of the resident stream that have a second coordinate.
    pub first: u32,
    pub count: u32,
    /// For each of the catalog's slots, where its light begins, or 0.
    pub places: Vec<u32>,
    /// Direction to the sun and its strength when the light was traced. The
    /// light holds for no other.
    #[serde(default)]
    pub sun: [f32; 4],
    /// Probes through the air of the level, for what has no light of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<Air>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
}
/// What the level looks like all around from the middle of each of its
/// reflection volumes, sharp in the first level and rougher in each after it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mirror {
    /// Texels along a face in the first level, a power of two.
    pub side: u32,
    pub levels: u32,
    /// Where each was taken, in the order of the environment's volumes.
    pub captures: Vec<[f32; 3]>,
}
impl Mirror {
    pub fn level(&self, level: u32) -> usize {
        6 * (self.side >> level).pow(2) as usize
    }
    /// Texels of one volume, level after level and face after face.
    pub fn each(&self) -> usize {
        (0..self.levels).map(|l| self.level(l)).sum()
    }
    pub fn texels(&self) -> usize {
        self.each() * self.captures.len()
    }
    pub fn check(&self) -> Result<(), String> {
        let side = self.side.is_power_of_two() && (8..=1024).contains(&self.side) && (1..=self.side.ilog2()).contains(&self.levels);
        let some = (1..=world::reflections::MAX_PROBES).contains(&self.captures.len()) && self.texels() <= 1 << 28;
        if side && some { Ok(()) } else { Err("invalid reflections of baked light".into()) }
    }
}
/// A box of probes, x first, then z, then y.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Air {
    pub dims: [u32; 3],
    /// The place of the first probe, and metres to the next.
    pub origin: [f32; 3],
    pub step: [f32; 3],
}
impl Air {
    pub fn count(&self) -> usize {
        self.dims.iter().map(|&d| d as usize).product()
    }
    /// Where probe `i` stands unless something solid is there.
    pub fn place(&self, i: usize) -> [f32; 3] {
        let [w, _, d] = self.dims.map(|d| d as usize);
        let cell = [i % w, i / (w * d), i / w % d];
        std::array::from_fn(|k| self.origin[k] + cell[k] as f32 * self.step[k])
    }
    pub fn check(&self) -> Result<(), String> {
        let whole = self.dims.iter().all(|d| (2..=4096).contains(d)) && self.count() <= MAX_PROBES;
        let real = self.origin.iter().all(|v| v.is_finite()) && self.step.iter().all(|v| v.is_finite() && *v > 0.);
        if whole && real { Ok(()) } else { Err("invalid probes of baked light".into()) }
    }
}
/// Where a part's light begins, in one word: page and corner. Never 0.
pub fn place(page: u32, corner: [u32; 2]) -> u32 {
    debug_assert!(page < MAX_PAGES && corner[0] < MAX_EDGE && corner[1] < MAX_EDGE);
    (page + 1) << 28 | corner[1] << 14 | corner[0]
}
/// The page and corner of a place that is not 0.
pub fn corner(place: u32) -> (u32, [u32; 2]) {
    ((place >> 28) - 1, [place & (MAX_EDGE - 1), place >> 14 & (MAX_EDGE - 1)])
}

/// What a bake has beside the light of its parts.
#[derive(Default)]
pub struct More {
    pub air: Option<(Air, Vec<u32>)>,
    pub mirror: Option<(Mirror, Vec<u32>)>,
}
/// What the page holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    /// Two 16-bit numbers for each vertex, in sixteenths of a texel from the
    /// corner of its part.
    pub coordinates: Vec<u32>,
    /// `rgb9e5` texels, layer after layer and page after page.
    pub texels: Vec<u32>,
    /// `PROBE` words for each probe of the air.
    pub air: Vec<u32>,
    /// `rgb9e5` texels of the reflection volumes.
    pub mirror: Vec<u32>,
}
impl Light {
    pub fn texels(&self) -> usize {
        self.size[0] as usize * self.size[1] as usize * self.pages as usize * self.layers as usize
    }
    pub fn check(&self, slots: usize) -> Result<(), String> {
        let [w, h] = self.size;
        let fits = |p: u32| p == 0 || p >> 28 != 0 && (corner(p).0 < self.pages && corner(p).1[0] < w && corner(p).1[1] < h);
        if w > MAX_EDGE || h > MAX_EDGE || self.pages > MAX_PAGES || self.layers > 4 || self.places.len() != slots || !self.places.iter().all(|&p| fits(p)) {
            return Err("invalid baked light".into());
        }
        self.air.as_ref().map_or(Ok(()), Air::check)?;
        self.mirror.as_ref().map_or(Ok(()), Mirror::check)
    }
    fn head(&self) -> [u32; 8] {
        let mirror = self.mirror.as_ref().map_or(0, Mirror::texels) as u32;
        [MAGIC, self.count, self.layers, self.size[0], self.size[1], self.pages, self.air.map_or(0, |a| a.count()) as u32, mirror]
    }
    pub fn write(&self, sheet: &Sheet) -> Vec<u8> {
        let head = self.head();
        let words = head.iter().chain(&sheet.coordinates).chain(&sheet.texels).chain(&sheet.air).chain(&sheet.mirror);
        words.flat_map(|w| w.to_le_bytes()).collect()
    }
    pub fn read(&self, bytes: &[u8]) -> Result<Sheet, String> {
        let words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        let head = self.head();
        let n = head.len();
        if bytes.len() % 4 != 0 || words.get(..n) != Some(&head) || words.len() != n + self.count as usize + self.texels() + head[6] as usize * PROBE + head[7] as usize {
            return Err("the page of baked light does not fit its level".into());
        }
        let (coordinates, rest) = words[n..].split_at(self.count as usize);
        let (texels, rest) = rest.split_at(self.texels());
        let (air, mirror) = rest.split_at(head[6] as usize * PROBE);
        Ok(Sheet { coordinates: coordinates.to_vec(), texels: texels.to_vec(), air: air.to_vec(), mirror: mirror.to_vec() })
    }
}

/// Three positive numbers with nine bits each and one exponent, as
/// `rgb9e5ufloat` stores them.
pub fn pack(c: [f32; 3]) -> u32 {
    let c = c.map(|x| if x > 0. { x.min(65408.) } else { 0. });
    let most = c[0].max(c[1]).max(c[2]);
    if most < 2f32.powi(-24) {
        return 0;
    }
    let mut e = (most.log2().floor() as i32).max(-16) + 16;
    let scale = |e: i32| 2f32.powi(e - 24);
    if (most / scale(e) + 0.5).floor() >= 512. {
        e += 1;
    }
    let [r, g, b] = c.map(|x| ((x / scale(e) + 0.5).floor() as u32).min(511));
    r | g << 9 | b << 18 | (e as u32) << 27
}
pub fn unpack(v: u32) -> [f32; 3] {
    let scale = 2f32.powi((v >> 27) as i32 - 24);
    [v & 511, v >> 9 & 511, v >> 18 & 511].map(|x| x as f32 * scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texels_keep_their_light_and_places_their_corner() {
        let mut worst = 0f32;
        for i in 0..4000 {
            let x = 1e-4 * 1.0045f32.powi(i);
            let c = [x, x * 0.37, x * 0.81];
            let back = unpack(pack(c));
            for k in 0..3 {
                worst = worst.max((back[k] - c[k]).abs() / x);
            }
        }
        assert!(worst < 1. / 510., "{worst}");
        assert_eq!(unpack(pack([0.5, 1., 0.25])), [0.5, 1., 0.25]);
        assert_eq!(pack([-1., 0., f32::NAN]), 0);
        assert_eq!(corner(place(14, [16383, 1])), (14, [16383, 1]));
        assert_ne!(place(0, [0, 0]), 0);
    }
    #[test]
    fn a_page_that_belongs_to_another_level_is_refused() {
        let air = Air { dims: [2, 2, 3], origin: [0.; 3], step: [1., 2., 3.] };
        let mirror = Mirror { side: 8, levels: 2, captures: vec![[1.; 3], [2.; 3]] };
        assert_eq!(mirror.texels(), 2 * 6 * (64 + 16));
        let light = Light { size: [4, 2], pages: 1, layers: 2, count: 3, places: vec![place(0, [0, 0]), 0], air: Some(air), mirror: Some(mirror), ..Default::default() };
        let sheet = Sheet { coordinates: vec![1, 2, 3], texels: (0..16).collect(), air: (0..12 * PROBE as u32).collect(), mirror: (0..960).collect() };
        assert_eq!((air.place(1), air.place(2), air.place(6)), ([1., 0., 0.], [0., 0., 3.], [0., 2., 0.]));
        let bytes = light.write(&sheet);
        assert_eq!(light.read(&bytes).unwrap(), sheet);
        assert!(light.check(2).is_ok() && light.check(3).is_err());
        assert!(light.read(&bytes[4..]).is_err());
        assert!(Light { count: 4, ..light.clone() }.read(&bytes).is_err());
        assert!(Light { air: None, ..light.clone() }.read(&bytes).is_err() && Light { mirror: None, ..light.clone() }.read(&bytes).is_err());
        assert!(Air { dims: [1, 2, 2], ..air }.check().is_err() && Air { step: [0.; 3], ..air }.check().is_err());
        assert!(Light { places: vec![place(1, [0, 0]), 0], ..light }.check(2).is_err());
    }
}
