//! Terrain kilometres across: one square lattice of heights with painted layer
//! weights and holes. The renderer draws the lattice at full detail near the
//! camera and at every second, fourth, … sample farther away. Physics, queries
//! and navigation always read the finest triangles, so a collision matches what
//! stands in front of the player.
//!
//! The base shape still comes from the terrain's form, height field and
//! brushes. Every corner is rounded to 1/1024 m and packed with the hole bit
//! into the 32-bit word the graphics card reads, so both sides hold the same
//! ground. Corners are computed in tiles on first use: a simulation that stays
//! in one valley never computes the other sixteen square kilometres.
use crate::{Result, Terrain, terrain::noise, valid_id};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::Vec2;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

/// Lattice cells along the edge of one drawn patch.
pub const PATCH: u32 = 32;
/// Corners along the edge of one tile of the cache.
pub const TILE: u32 = 64;
pub const MAX_LAYERS: usize = 4;
/// Farthest authored coordinate, height and highest cell count of a landscape.
pub const REACH: f32 = 16384.;
pub const HEIGHT: f32 = 4000.;
pub const MAX_CELLS: u32 = 4096;
/// The word's lowest bit: the cell towards +X and +Z of this corner is a hole.
pub const HOLE: u32 = 1;
const STEP: f32 = 1024.;
const ZERO: i32 = 1 << 23;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase", default)]
pub struct Landscape {
    pub center: [f32; 2],
    /// Metres between neighbouring height samples.
    pub spacing: f32,
    /// Cells along each side: a power of two times 32.
    pub cells: u32,
    /// Octaves of value noise added to the base shape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bands: Vec<Band>,
    /// A height map stretched over the whole square.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heights: Option<Raster>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    /// Applied in order. A stroke covers what earlier strokes painted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paint: Vec<Stroke>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Hole>,
    #[serde(skip)]
    cache: Cache,
}
impl Default for Landscape {
    fn default() -> Self {
        Self {
            center: [0.; 2],
            spacing: 2.,
            cells: 2048,
            bands: vec![],
            heights: None,
            layers: vec![],
            paint: vec![],
            holes: vec![],
            cache: Default::default(),
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Band {
    /// Metres between the lowest and the highest point of this octave.
    pub relief: f32,
    pub wavelength: f32,
    /// Fold the noise into sharp crests.
    #[serde(default)]
    pub ridges: bool,
}
/// Little-endian unsigned 16-bit heights, row by row from the smallest X and Z,
/// in base64. 0 is `low` and 65535 is `high`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Raster {
    pub columns: u32,
    pub rows: u32,
    pub low: f32,
    pub high: f32,
    pub data: String,
}
/// One byte per sample over the whole square, in base64.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Mask {
    pub columns: u32,
    pub rows: u32,
    pub data: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Layer {
    pub id: String,
    pub material: String,
    pub meters: f32,
    /// Navigation avoids ground that this layer covers more than half of.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub walkable: bool,
    /// Weights before the first stroke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
}
fn yes() -> bool {
    true
}
/// A dab at one point or a brush drawn along several.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Stroke {
    /// Without a layer the stroke wipes paint away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    pub points: Vec<[f32; 2]>,
    pub radius: f32,
    /// Fraction of the radius with full strength.
    #[serde(default)]
    pub core: f32,
    #[serde(default = "one")]
    pub weight: f32,
}
fn one() -> f32 {
    1.
}
/// A circle with `radius` or an upright rectangle with `size`. Every lattice
/// cell whose centre lies inside is open.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Hole {
    pub center: [f32; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 2]>,
}
impl Hole {
    fn half(&self) -> Vec2 {
        self.radius.map_or(Vec2::from(self.size.unwrap_or([0.; 2])) * 0.5, Vec2::splat)
    }
    pub(crate) fn near(&self, p: Vec2, reach: f32) -> bool {
        ((p - Vec2::from(self.center)).abs() - self.half()).max(Vec2::ZERO).length_squared() <= reach * reach
    }
    fn contains(&self, p: Vec2) -> bool {
        let d = p - Vec2::from(self.center);
        self.radius.map_or_else(|| d.abs().cmple(self.half()).all(), |r| d.length_squared() <= r * r)
    }
}

pub struct Tile {
    /// `TILE`² corners. Those past the last corner repeat it.
    pub words: Vec<u32>,
    pub low: f32,
    pub high: f32,
    pub open: bool,
}
#[derive(Default)]
struct Shared {
    /// Everything the corners were computed from, set with the first tile.
    source: OnceLock<String>,
    tiles: OnceLock<Vec<OnceLock<Tile>>>,
    heights: OnceLock<Vec<f32>>,
    masks: OnceLock<Vec<Vec<u8>>>,
}
/// Clones share the computed corners. `Terrain::changed` starts afresh.
#[derive(Clone, Default)]
struct Cache(Arc<Shared>);
impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

pub fn unpack(word: u32) -> f32 {
    ((word >> 8) as i32 - ZERO) as f32 / STEP
}
fn pack(height: f32, open: bool) -> u32 {
    ((((height * STEP).round() as i32 + ZERO) as u32) << 8) | u32::from(open)
}
/// Squared distance from a point to a polyline.
fn distance2(p: Vec2, points: &[[f32; 2]]) -> f32 {
    let mut best = p.distance_squared(points[0].into());
    for pair in points.windows(2) {
        let a = Vec2::from(pair[0]);
        let d = Vec2::from(pair[1]) - a;
        let t = ((p - a).dot(d) / d.length_squared().max(0.0001)).clamp(0., 1.);
        best = best.min(p.distance_squared(a + d * t));
    }
    best
}
fn bilinear(columns: u32, rows: u32, u: f32, v: f32, at: impl Fn(usize) -> f32) -> f32 {
    let u = u.clamp(0., 1.) * (columns - 1) as f32;
    let v = v.clamp(0., 1.) * (rows - 1) as f32;
    let i = (u as u32).min(columns - 2);
    let j = (v as u32).min(rows - 2);
    let (a, b) = (u - i as f32, v - j as f32);
    let row = |j: u32| {
        let k = (j * columns + i) as usize;
        at(k) * (1. - a) + at(k + 1) * a
    };
    row(j) * (1. - b) + row(j + 1) * b
}
/// Catmull-Rom through the samples, so a map coarser than the lattice has no
/// creases along its own grid.
fn cubic(columns: u32, rows: u32, u: f32, v: f32, at: &[f32]) -> f32 {
    let u = u.clamp(0., 1.) * (columns - 1) as f32;
    let v = v.clamp(0., 1.) * (rows - 1) as f32;
    let i = (u as i32).min(columns as i32 - 2);
    let j = (v as i32).min(rows as i32 - 2);
    let weights = |t: f32| {
        [
            ((2. - t) * t - 1.) * t * 0.5,
            ((3. * t - 5.) * t * t + 2.) * 0.5,
            ((4. - 3. * t) * t + 1.) * t * 0.5,
            (t - 1.) * t * t * 0.5,
        ]
    };
    let (a, b) = (weights(u - i as f32), weights(v - j as f32));
    let mut sum = 0.;
    for (dj, b) in b.iter().enumerate() {
        let row = (j + dj as i32 - 1).clamp(0, rows as i32 - 1) as usize * columns as usize;
        let mut line = 0.;
        for (di, a) in a.iter().enumerate() {
            line += at[row + (i + di as i32 - 1).clamp(0, columns as i32 - 1) as usize] * a;
        }
        sum += line * b;
    }
    sum
}

impl Landscape {
    pub fn size(&self) -> f32 {
        self.cells as f32 * self.spacing
    }
    pub fn origin(&self) -> Vec2 {
        Vec2::from(self.center) - self.size() * 0.5
    }
    pub fn inside(&self, x: f32, z: f32) -> bool {
        let p = Vec2::new(x, z) - self.origin();
        p.cmpge(Vec2::ZERO).all() && p.cmplt(Vec2::splat(self.size())).all()
    }
    pub(crate) fn bounded(&self) -> bool {
        self.cells.is_multiple_of(PATCH)
            && (self.cells / PATCH).is_power_of_two()
            && self.cells <= MAX_CELLS
            && (0.25..=16.).contains(&self.spacing)
    }
    pub(crate) fn validate(&self, t: &Terrain) -> Result<()> {
        if matches!(t.form, crate::Landform::Valley | crate::Landform::Void) {
            return Err("A landscape needs a flat, hills or island form".into());
        }
        if t.cell_patch.is_some() {
            return Err("Use either a landscape or streamed terrain cells in one level".into());
        }
        if !self.bounded() || !self.center.iter().all(|v| v.abs() <= REACH * 0.5) {
            return Err("A landscape has 32, 64, 128, … 4096 cells per side, spacing 0.25–16 m and its center within ±8192 m".into());
        }
        if self.bands.len() > 12
            || self.bands.iter().any(|b| {
                !(0.0..=2000.).contains(&b.relief) || !(1.0..=8192.).contains(&b.wavelength)
            })
        {
            return Err("Use at most 12 noise bands with relief 0–2000 m and wavelength 1–8192 m".into());
        }
        let grid = |c: u32, r: u32| (2..=4097).contains(&c) && (2..=4097).contains(&r);
        if let Some(h) = &self.heights {
            if !grid(h.columns, h.rows)
                || !(-HEIGHT..=HEIGHT).contains(&h.low)
                || !(h.low..=HEIGHT).contains(&h.high)
            {
                return Err("A height map has 2–4097 rows and columns and heights within ±4000 m, low first".into());
            }
            if decoded(&h.data) != Some(h.columns as usize * h.rows as usize * 2) {
                return Err("Height map data is base64 of columns × rows little-endian 16-bit values".into());
            }
        }
        if self.layers.len() > MAX_LAYERS {
            return Err("Use up to four painted layers".into());
        }
        for (i, l) in self.layers.iter().enumerate() {
            if !valid_id(&l.id) || self.layers[..i].iter().any(|v| v.id == l.id) {
                return Err("Painted layers need distinct IDs".into());
            }
            if !valid_id(&l.material) || !(0.05..=500.).contains(&l.meters) {
                return Err("Painted layers need a surface asset and a repeat size of 0.05–500 m".into());
            }
            if let Some(m) = &l.mask
                && (!grid(m.columns, m.rows)
                    || decoded(&m.data) != Some(m.columns as usize * m.rows as usize))
            {
                return Err("A layer mask has 2–4097 rows and columns and base64 of one byte per sample".into());
            }
        }
        let point = |p: &[f32; 2]| p.iter().all(|v| v.abs() <= REACH);
        if self.paint.len() > 4096 || self.paint.iter().map(|s| s.points.len()).sum::<usize>() > 16384 {
            return Err("Use at most 4096 paint strokes and 16384 stroke points".into());
        }
        for s in &self.paint {
            if s.points.is_empty()
                || !s.points.iter().all(point)
                || !(0.25..=4096.).contains(&s.radius)
                || !(0.0..=0.99).contains(&s.core)
                || !(0.0..=1.).contains(&s.weight)
            {
                return Err("A paint stroke needs points, radius 0.25–4096 m, core 0–0.99 and weight 0–1".into());
            }
            if let Some(id) = &s.layer
                && !self.layers.iter().any(|l| l.id == *id)
            {
                return Err(format!("Paint names the missing layer {id}"));
            }
        }
        if self.holes.len() > 1024
            || self.holes.iter().any(|h| {
                !point(&h.center)
                    || h.radius.is_some() == h.size.is_some()
                    || !(h.half().min_element() >= 0.125 && h.half().max_element() <= 2048.)
            })
        {
            return Err("Use at most 1024 holes, each with either a radius or a size of 0.25–4096 m".into());
        }
        if let Some(source) = self.cache.0.source.get()
            && *source != t.source()
        {
            return Err("Terrain was edited after its heights were computed. Call Terrain::changed after an edit".into());
        }
        Ok(())
    }
    /// Forget computed corners, for this terrain alone.
    pub(crate) fn forget(&mut self) {
        self.cache = Cache::default();
    }
    fn heights(&self) -> &[f32] {
        self.cache.0.heights.get_or_init(|| {
            let Some(h) = &self.heights else { return vec![] };
            STANDARD
                .decode(&h.data)
                .unwrap_or_default()
                .chunks_exact(2)
                .map(|b| h.low + (h.high - h.low) * (f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.))
                .collect()
        })
    }
    fn masks(&self) -> &[Vec<u8>] {
        self.cache.0.masks.get_or_init(|| {
            self.layers
                .iter()
                .map(|l| l.mask.as_ref().map(|m| STANDARD.decode(&m.data).unwrap_or_default()).unwrap_or_default())
                .collect()
        })
    }
    /// The form's own height plus noise bands and the height map.
    pub(crate) fn lift(&self, x: f32, z: f32) -> f32 {
        let mut y = 0.;
        for (k, b) in self.bands.iter().enumerate() {
            // A 3-4-5 rotation per octave hides the noise grid.
            let (mut u, mut v) = (x / b.wavelength, z / b.wavelength);
            for _ in 0..k {
                (u, v) = (u * 0.8 - v * 0.6 + 17.3, u * 0.6 + v * 0.8 - 5.7);
            }
            let n = noise(u, v);
            y += b.relief * if b.ridges { 0.5 - (n * 2. - 1.).abs() } else { n - 0.5 };
        }
        if let Some(h) = &self.heights {
            let at = self.heights();
            if at.len() == h.columns as usize * h.rows as usize {
                let p = (Vec2::new(x, z) - self.origin()) / self.size();
                y += cubic(h.columns, h.rows, p.x, p.y, at);
            }
        }
        y
    }
    pub fn tiles(&self) -> u32 {
        self.cells / TILE + 1
    }
    pub fn tile(&self, t: &Terrain, i: u32, j: u32) -> &Tile {
        let n = self.tiles();
        let all = self.cache.0.tiles.get_or_init(|| {
            let _ = self.cache.0.source.set(t.source());
            (0..n * n).map(|_| OnceLock::new()).collect()
        });
        all[(j * n + i) as usize].get_or_init(|| self.compute(t, i, j))
    }
    fn compute(&self, t: &Terrain, ti: u32, tj: u32) -> Tile {
        let origin = self.origin();
        let corner = |i: u32| (i.min(self.cells)) as f32 * self.spacing;
        let lo = origin + Vec2::new(corner(ti * TILE), corner(tj * TILE));
        let hi = origin + Vec2::new(corner(ti * TILE + TILE), corner(tj * TILE + TILE));
        let reaches = |c: Vec2, r: f32| c.clamp(lo, hi).distance_squared(c) <= r * r;
        let brushes = t
            .brushes
            .iter()
            .filter(|b| reaches(b.center.into(), b.radius))
            .collect::<Vec<_>>();
        let holes = self
            .holes
            .iter()
            .filter(|h| {
                let c = Vec2::from(h.center);
                let gap = (c.clamp(lo, hi) - c).abs();
                gap.cmple(h.half()).all()
            })
            .collect::<Vec<_>>();
        let mut tile = Tile {
            words: Vec::with_capacity((TILE * TILE) as usize),
            low: f32::INFINITY,
            high: f32::NEG_INFINITY,
            open: false,
        };
        for j in 0..TILE {
            for i in 0..TILE {
                let (ci, cj) = (ti * TILE + i, tj * TILE + j);
                let p = origin + Vec2::new(corner(ci), corner(cj));
                let y = t.relief_at(p.x, p.y, brushes.iter().copied()).clamp(-HEIGHT, HEIGHT);
                let open = ci < self.cells
                    && cj < self.cells
                    && holes.iter().any(|h| h.contains(p + self.spacing * 0.5));
                let word = pack(if y.is_finite() { y } else { 0. }, open);
                let y = unpack(word);
                tile.low = tile.low.min(y);
                tile.high = tile.high.max(y);
                tile.open |= open;
                tile.words.push(word);
            }
        }
        tile
    }
    /// The packed corner, with indices past the edge clamped to it.
    pub fn word(&self, t: &Terrain, i: u32, j: u32) -> u32 {
        let (i, j) = (i.min(self.cells), j.min(self.cells));
        self.tile(t, i / TILE, j / TILE).words[(j % TILE * TILE + i % TILE) as usize]
    }
    fn cell(&self, x: f32, z: f32) -> (u32, u32, f32, f32) {
        let p = ((Vec2::new(x, z) - self.origin()) / self.spacing).clamp(Vec2::ZERO, Vec2::splat(self.cells as f32));
        let i = (p.x as u32).min(self.cells - 1);
        let j = (p.y as u32).min(self.cells - 1);
        (i, j, p.x - i as f32, p.y - j as f32)
    }
    pub(crate) fn height(&self, t: &Terrain, x: f32, z: f32) -> f32 {
        let (i, j, a, b) = self.cell(x, z);
        let at = |i, j| unpack(self.word(t, i, j));
        let (first, last) = (at(i, j), at(i + 1, j + 1));
        // Every cell is split along the diagonal towards +X and +Z.
        if a >= b {
            let side = at(i + 1, j);
            first + (side - first) * a + (last - side) * b
        } else {
            let side = at(i, j + 1);
            first + (side - first) * b + (last - side) * a
        }
    }
    pub(crate) fn open(&self, t: &Terrain, x: f32, z: f32) -> bool {
        if self.holes.is_empty() || !self.inside(x, z) {
            return false;
        }
        let (i, j, ..) = self.cell(x, z);
        self.word(t, i, j) & HOLE != 0
    }
    /// Compute every corner now, on all cores where there are threads.
    pub fn fill(&self, t: &Terrain) {
        let n = self.tiles();
        let all = (0..n * n).collect::<Vec<_>>();
        self.tile(t, 0, 0);
        crate::parallel::with_threads(crate::parallel::configured_threads(), || {
            crate::parallel::par_map_indexed(&all, 2, |_, &k| {
                self.tile(t, k % n, k / n);
            });
        });
    }
    /// The strokes that reach a rectangle, for sampling many points inside it.
    pub fn brushwork(&self, lo: Vec2, hi: Vec2) -> Paint<'_> {
        let strokes = self
            .paint
            .iter()
            .filter(|s| {
                let (mut a, mut b) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
                for &p in &s.points {
                    a = a.min(p.into());
                    b = b.max(p.into());
                }
                (a - s.radius).cmple(hi).all() && (b + s.radius).cmpge(lo).all()
            })
            .map(|s| (s, s.layer.as_ref().and_then(|id| self.layers.iter().position(|l| l.id == *id))))
            .collect();
        Paint { land: self, strokes }
    }
    /// Painted weights at a point. What they leave to one is unpainted ground.
    pub fn weights(&self, x: f32, z: f32) -> [f32; MAX_LAYERS] {
        let p = Vec2::new(x, z);
        self.brushwork(p, p).weights(p)
    }
    /// The painted layer that covers more than half of the ground here.
    pub fn layer(&self, x: f32, z: f32) -> Option<&Layer> {
        if self.layers.is_empty() {
            return None;
        }
        let w = self.weights(x, z);
        self.layers.iter().zip(w).find(|(_, w)| *w > 0.5).map(|(l, _)| l)
    }
    pub(crate) fn walkable(&self, x: f32, z: f32) -> bool {
        self.layers.iter().all(|l| l.walkable) || self.layer(x, z).is_none_or(|l| l.walkable)
    }
}
fn decoded(data: &str) -> Option<usize> {
    STANDARD.decode(data).ok().map(|v| v.len())
}

pub struct Paint<'a> {
    land: &'a Landscape,
    strokes: Vec<(&'a Stroke, Option<usize>)>,
}
impl Paint<'_> {
    pub fn weights(&self, p: Vec2) -> [f32; MAX_LAYERS] {
        let mut out = [0f32; MAX_LAYERS];
        let at = (p - self.land.origin()) / self.land.size();
        let mut sum = 0.;
        for (k, (layer, bytes)) in self.land.layers.iter().zip(self.land.masks()).enumerate() {
            if let Some(m) = &layer.mask
                && bytes.len() == m.columns as usize * m.rows as usize
            {
                out[k] = bilinear(m.columns, m.rows, at.x, at.y, |i| f32::from(bytes[i])) / 255.;
                sum += out[k];
            }
        }
        if sum > 1. {
            for w in &mut out {
                *w /= sum
            }
        }
        for &(s, layer) in &self.strokes {
            let d2 = distance2(p, &s.points);
            if d2 >= s.radius * s.radius {
                continue;
            }
            let k = s.weight * (1. - crate::terrain::smooth(s.core * s.radius, s.radius, d2.sqrt()));
            for w in &mut out {
                *w *= 1. - k
            }
            if let Some(layer) = layer {
                out[layer] += k
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn terrain(value: serde_json::Value) -> Terrain {
        let t: Terrain = serde_json::from_value(json!({"form":"hills","relief":3.,"landscape":value,
            "surfaces":{"ground":{"material":"soil","meters":2.}}})).unwrap();
        t.validate().unwrap();
        t
    }
    #[test]
    fn heights_pass_through_the_corners_and_lie_on_one_diagonal() {
        let t = terrain(json!({"cells":64,"spacing":2.,"bands":[{"relief":20.,"wavelength":40.}]}));
        let l = t.landscape.as_ref().unwrap();
        for (i, j) in [(0, 0), (3, 9), (63, 64), (64, 64)] {
            let p = l.origin() + Vec2::new(i as f32, j as f32) * 2.;
            assert_eq!(t.height(p.x, p.y), unpack(l.word(&t, i, j)));
        }
        let p = l.origin() + Vec2::new(10., 10.) * 2.;
        let middle = t.height(p.x + 1., p.y + 1.);
        let ends = (t.height(p.x, p.y) + t.height(p.x + 2., p.y + 2.)) * 0.5;
        assert!((middle - ends).abs() < 0.0005);
        // Beyond the edge the border height continues.
        assert_eq!(t.height(1000., 0.), t.height(64., 0.));
    }
    #[test]
    fn holes_follow_cells_and_leave_the_heights_alone() {
        let whole = terrain(json!({"cells":64,"spacing":1.}));
        let t = terrain(json!({"cells":64,"spacing":1.,"holes":[{"center":[4.,4.],"size":[4.,2.]},{"center":[-9.,0.],"radius":2.}]}));
        assert!(t.hole(4., 4.) && t.hole(2.1, 3.1) && !t.hole(1.9, 4.) && !t.hole(4., 5.1));
        assert!(t.hole_near(4., 8., 3.1) && !t.hole_near(4., 8., 2.9) && !whole.hole_near(4., 4., 9.));
        assert!(t.hole(-9., 0.) && !t.hole(-9., 2.6) && !t.hole(500., 0.));
        assert_eq!(t.height(4., 4.), whole.height(4., 4.));
        assert_eq!(t.floor(4., 4.), f32::NEG_INFINITY);
    }
    #[test]
    fn a_room_below_the_ground_reaches_past_its_hole() {
        let holes = json!([{"center":[0.,0.],"size":[8.,8.]}]);
        let of = |holes: &serde_json::Value| -> Terrain {
            serde_json::from_value(json!({"form":"flat","elevation":3,"landscape":{"cells":64,"spacing":1.,"holes":holes}})).unwrap()
        };
        let (t, whole) = (of(&holes), of(&json!([])));
        let p = |x: f32, y: f32| glam::Vec3::new(x, y, 0.);
        assert!(t.under(p(10., 2.), 0.5) && !t.under(p(10., 2.8), 0.5) && t.under(p(0., 2.), 0.5));
        assert_eq!([t.ground_at(p(10., -1.), 0.), t.ground_at(p(0., 5.), 0.), t.ground_at(p(10., 4.), 0.)], [None, None, Some(3.)]);
        // Without holes a thing under the ground has only sunk into it.
        assert!(!whole.under(p(10., -1.), 0.) && whole.ground_at(p(10., -1.), 0.) == Some(3.));
        // What creeps up to the ground from below stays there, what lies on it too.
        assert_eq!([t.sheet(p(10., 2.9), p(10., 2.94)), t.sheet(p(10., 2.96), p(10., 2.9)), t.sheet(p(0., 1.), p(0., 1.))], [Some((2.9, true)), Some((3., false)), None]);
        assert_eq!(whole.sheet(p(10., -1.), p(10., -1.)), Some((3., false)));
        // Beside the hole: into the room, up through the hole, up through the soil.
        assert!(t.under_facing(p(10., -1.), p(20., -1.)) && t.under_facing(p(6., 0.), p(-6., 9.)));
        assert!(!t.under_facing(p(10., -1.), p(20., 6.)) && !t.under_facing(p(10., 4.), p(0., -1.)));
        assert!(!whole.under_facing(p(10., -1.), p(20., -1.)));
    }
    #[test]
    fn strokes_cover_earlier_paint_and_the_eraser_uncovers_the_ground() {
        let t = terrain(json!({"cells":64,"spacing":1.,"layers":[
            {"id":"moss","material":"m","meters":2.},{"id":"lava","material":"l","meters":2.,"walkable":false}],
            "paint":[{"layer":"moss","points":[[-20.,0.],[20.,0.]],"radius":4.,"core":0.9},
                {"layer":"lava","points":[[0.,0.]],"radius":4.,"core":0.5},
                {"points":[[15.,0.]],"radius":3.,"core":0.9}]}));
        let l = t.landscape.as_ref().unwrap();
        assert_eq!(l.weights(-10., 1.), [1., 0., 0., 0.]);
        assert_eq!(l.weights(0., 0.), [0., 1., 0., 0.]);
        assert_eq!(l.weights(15., 0.), [0.; 4]);
        assert_eq!(l.weights(0., 9.), [0.; 4]);
        assert_eq!(l.layer(0., 0.).unwrap().id, "lava");
        assert!(l.walkable(-10., 0.) && !l.walkable(0., 0.));
    }
    #[test]
    fn a_height_map_is_met_at_its_own_samples() {
        let row = [0u16, 65535, 0, 65535, 0];
        let data = STANDARD.encode((0..5).flat_map(|_| row.map(u16::to_le_bytes)).flatten().collect::<Vec<_>>());
        let mut t = terrain(json!({"cells":32,"spacing":1.,"heights":{"columns":5,"rows":5,"low":-10.,"high":30.,"data":data}}));
        t.relief = 0.;
        t.changed();
        assert!((t.height(-8., 3.) - 30.).abs() < 0.001 && (t.height(0., 0.) + 10.).abs() < 0.001);
        t.landscape.as_mut().unwrap().heights.as_mut().unwrap().rows = 4;
        assert!(t.validate().is_err());
    }
    #[test]
    fn a_silent_edit_after_sampling_is_reported() {
        let mut t = terrain(json!({"cells":32,"spacing":1.}));
        let before = t.height(0., 0.);
        t.elevation = 5.;
        assert!(t.validate().is_err());
        t.changed();
        t.validate().unwrap();
        assert!((t.height(0., 0.) - before - 5.).abs() < 0.002);
    }
    #[test]
    fn filling_ahead_gives_the_same_corners() {
        let spec = json!({"cells":256,"spacing":2.,"bands":[{"relief":90.,"wavelength":300.,"ridges":true},{"relief":20.,"wavelength":70.}],
            "holes":[{"center":[30.,30.],"radius":9.}]});
        let (a, b) = (terrain(spec.clone()), terrain(spec));
        a.landscape.as_ref().unwrap().fill(&a);
        let (la, lb) = (a.landscape.as_ref().unwrap(), b.landscape.as_ref().unwrap());
        for k in 0..400u32 {
            let (i, j) = (k * 37 % 257, k * 91 % 257);
            assert_eq!(la.word(&a, i, j), lb.word(&b, i, j));
        }
    }
}
#[cfg(test)]
mod world_tests;
