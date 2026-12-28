//! Stream a Fluid Studio simulation into linear RGBA8 volume textures.
//!
//! Fit one grid to the union of the chosen frames' bounds, then pass one
//! decoded [Volume] at a time. Coordinates stay fixed even as sparse bricks
//! move, appear or vanish. Use the original film plan for frame times.
//!
//! Texels run in X, then Y (up), then Z. There is a clear voxel on each side.
//! Interpolate the four linear coefficients in space and time *before*
//! integrating the ray, using distances in baked metres. A is not opacity.
//!
//! - R * extinction = optical depth per metre, including young soot.
//! - G * 8 = optical depth toward the sky. Transmission is exp(-8 G).
//! - (B * [1,.22,.035] + A * [1,.72,.42]) * emission = radiance per metre.
//!
//! The authoring player owns file I/O and any packing of frames into atlases.
//! This module requires neither a player nor a graphics device.
use crate::doc::Look;
use crate::order::Range;
use crate::volume::{CELLS, EDGE, Volume};
use std::array;

const MAX_EDGE: usize = 48;
const DEPTH: f32 = 8.0;

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// Texture width in texels, including the clear rim.
    pub edge: u32,
    /// Existing Fluid Studio look, in linear light. Exposure belongs to the scene.
    pub smoke: [f32; 3],
    pub density: f32,
    pub glow: f32,
    pub warmer: f32,
    /// Optional heat transfer for a film-matched volume. Unset uses
    /// radiance from the Studio colour temperature and glow controls.
    pub heat: Option<[f32; 2]>,
    /// Concentrate early frames on the source of an expanding cloud.
    pub follow: bool,
    pub air: f32,
    /// Smoke + flame giving R=1. Raise for dense gas or lower for fine wisps.
    pub density_range: f32,
    /// Radiance per metre at full B or A. One setting for the whole film.
    pub emission_range: f32,
    /// Extra clear space on all sides in metres, in addition to the rim.
    pub padding: f32,
    /// Multiplier for the extinction used by the skylight pass.
    pub shadow: f32,
    /// Fraction of sky light from four slanted directions. Zero is overhead only.
    pub spread: f32,
    /// Fixed, balanced rounding of thin smoke on the 3D grid. No frame seed.
    pub dither: bool,
}

impl Settings {
    pub fn new(edge: u32, look: &Look, air: f32) -> Self {
        Self {
            edge,
            smoke: look.smoke,
            density: look.density,
            glow: look.glow,
            warmer: look.warmer,
            heat: None,
            follow: false,
            air,
            density_range: 1.0,
            emission_range: 32.0,
            padding: 0.0,
            shadow: 1.0,
            spread: 0.6,
            dither: true,
        }
    }

    fn check(&self) -> Result<(), String> {
        if !matches!(self.edge, 24 | 32 | 48) {
            return Err("Choose 24, 32 or 48 voxels per edge".into());
        }
        if self
            .heat
            .is_some_and(|[a, b]| !(0. <= a && a < b && b <= 65504.))
        {
            return Err("heatRange requires two increasing temperatures above ambient".into());
        }
        if !self.smoke.iter().all(|x| (0.0..=1.0).contains(x))
            || !(0.0..=10_000.0).contains(&self.density)
            || !(0.0..=1000.0).contains(&self.glow)
            || !(-2000.0..=6000.0).contains(&self.warmer)
            || !(150.0..=400.0).contains(&self.air)
        {
            return Err("Invalid smoke, density, glow, warmer or air temperature".into());
        }
        if !(1e-6..=131_008.0).contains(&self.density_range)
            || !(1e-6..=1e12).contains(&self.emission_range)
            || !self.padding.is_finite()
            || self.padding < 0.0
            || !(0.0..=100.0).contains(&self.shadow)
            || !(0.0..=1.0).contains(&self.spread)
        {
            return Err(
                "Invalid volume density range, emission range, padding, shadow or spread".into(),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Grid {
    pub edge: u32,
    /// Minimum corner of the full texture, rim included, in simulation metres.
    pub origin: [f32; 3],
    /// Width in metres on every axis, rim included.
    pub extent: f32,
    pub extinction: f32,
    pub emission: f32,
    pub smoke: [f32; 3],
    settings: Settings,
}

/// Densities integrated over space. Compare these to tune bounds and ranges
/// without ever normalizing a frame by its own peak.
#[derive(Default, Clone, Copy, Debug)]
pub struct Statistics {
    /// Incoming smoke + young soot, including any outside the grid.
    pub input: f64,
    /// Inside the requested domain, before clamping and rounding.
    pub covered: f64,
    /// How much the upper limit of the red channel removed.
    pub clipped: f64,
    /// What remains in the bytes, in the same units as input.
    pub encoded: f64,
    /// Highest voxel density after filtering, before clamping.
    pub peak: f32,
    /// Emissive voxels whose colour needed to be scaled to fit.
    pub hot_clipped: u32,
    /// Brightest filtered emissivity, before choosing the clip-wide scale.
    pub radiance: f32,
    /// Half-open XYZ bounds in texels, padded by one for trilinear filtering.
    /// Union adjacent frames when cropping the ray box. Shadow by itself
    /// does not make an empty voxel visible.
    pub occupied: Option<([u32; 3], [u32; 3])>,
}

// Never allocate the bounding box of sparse input. Studio writes sorted
// brick positions. Older importers can order bricks differently.
fn check_frame(v: &Volume) -> Result<(), String> {
    let n = v.places.len();
    if !v.cell.is_finite()
        || v.cell <= 0.0
        || !v.origin.iter().all(|x| x.is_finite())
        || !v.time.is_finite()
    {
        return Err("Invalid volume cell width, origin or time".into());
    }
    let cells = n.checked_mul(CELLS).ok_or("Too many gas cells")?;
    if cells != v.gas.len()
        || !v.most.is_empty() && v.most.len() != n
        || !v.motion.is_empty() && v.motion.len() != cells
        || !v.drift.is_empty() && v.drift.len() != cells / 8
    {
        return Err("Volume brick and cell counts disagree".into());
    }
    if !v.places.is_sorted() {
        // Cap the fallback sort at 3 MiB. No auxiliary storage on normal runs.
        if n > 262_144 {
            return Err("Sort large volumes by brick position before resampling".into());
        }
        let mut places = v.places.clone();
        places.sort_unstable();
        distinct(&places)?;
    } else {
        distinct(&v.places)?;
    }
    Ok(())
}

fn distinct(places: &[[i32; 3]]) -> Result<(), String> {
    if places.windows(2).any(|p| p[0] == p[1]) {
        return Err("A volume repeats a brick position".into());
    }
    Ok(())
}

#[inline]
fn gas(g: [half::f16; 4]) -> Result<[f32; 4], String> {
    let mut v = g.map(half::f16::to_f32);
    // A filtered edge in a half-precision solver may undershoot zero by
    // a subnormal. Half floats can also flush these to zero on the GPU.
    for i in [0, 2, 3] {
        if v[i] > -half::f16::MIN_POSITIVE.to_f32() && v[i] < 0.0 {
            v[i] = 0.;
        }
    }
    if !v.iter().all(|x| x.is_finite()) || v[0] < 0.0 || v[2] < 0.0 || v[3] < 0.0 {
        return Err("Non-finite gas or negative smoke, fuel or flame".into());
    }
    Ok(v)
}

#[test]
fn resample_handles_only_subnormal_solver_undershoot() {
    let near = half::f16::from_bits(0x8009);
    let invalid = -half::f16::MIN_POSITIVE;
    assert_eq!(gas([near; 4]).unwrap(), [0., near.to_f32(), 0., 0.]);
    assert!(gas([invalid; 4]).is_err());
    assert!(gas([half::f16::NAN; 4]).is_err());
}

/// Tight cell bounds for a streaming first pass when no Run is available.
/// With a Run, the union of moment.whole.or(moment.visible) for the chosen
/// frames usually makes a better crop by omitting invisible traces.
pub fn gas_bounds(v: &Volume) -> Result<Option<Range>, String> {
    occupied(v, 0.)
}
fn occupied(v: &Volume, floor: f32) -> Result<Option<Range>, String> {
    check_frame(v)?;
    let mut lo = [i64::MAX; 3];
    let mut hi = [i64::MIN; 3];
    for (place, cells) in v.places.iter().zip(v.gas.chunks_exact(CELLS)) {
        let start = place.map(|x| i64::from(x) * i64::from(EDGE));
        for (i, &g) in cells.iter().enumerate() {
            let [d, _, _, flame] = gas(g)?;
            if d + flame <= floor {
                continue;
            }
            let offset = [i % 8, i / 8 % 8, i / 64];
            for k in 0..3 {
                let p = start[k] + offset[k] as i64;
                lo[k] = lo[k].min(p);
                hi[k] = hi[k].max(p + 1);
            }
        }
    }
    if lo[0] == i64::MAX {
        return Ok(None);
    }
    let point = |q: [i64; 3]| -> [f32; 3] {
        array::from_fn(|k| (f64::from(v.origin[k]) + q[k] as f64 * f64::from(v.cell)) as f32)
    };
    let range = (point(lo), point(hi));
    check_bounds(range)?;
    Ok(Some(range))
}

fn check_bounds((lo, hi): Range) -> Result<(), String> {
    if (0..3).any(|i| !(lo[i].is_finite() && hi[i].is_finite() && lo[i] < hi[i])) {
        return Err("A gas volume needs ordered, finite bounds on all three axes".into());
    }
    Ok(())
}

// Integrate the linear basis of each destination voxel over one source cell.
// A falling cell's contribution moves continuously from one voxel to the next.
// Along each axis the coefficients sum to the input width in destination
// voxels. Their product therefore conserves mass, even across brick boundaries.
#[derive(Clone, Copy)]
struct Span {
    first: usize,
    end: usize,
    w: [f32; MAX_EDGE],
}
impl Span {
    fn new(a: f64, b: f64, edge: usize) -> Self {
        let mut result = Self {
            first: 0,
            end: 0,
            w: [0.0; MAX_EDGE],
        };
        // Integer coordinates denote voxel centres here. One clear voxel
        // plus half a voxel to accommodate the filter on each outer face.
        let l = a.max(1.0);
        let r = b.min(edge as f64 - 2.0);
        if l >= r {
            return result;
        }
        result.first = l.floor() as usize;
        result.end = (r.ceil() as usize + 1).min(edge - 1);
        fn area(t: f64) -> f64 {
            if t <= -1.0 {
                0.0
            } else if t < 0.0 {
                0.5 * (t + 1.0).powi(2)
            } else if t < 1.0 {
                1.0 - 0.5 * (1.0 - t).powi(2)
            } else {
                1.0
            }
        }
        for j in result.first..result.end {
            result.w[j] = (area(r - j as f64) - area(l - j as f64)) as f32;
        }
        result
    }
}

/// The only temporary data a volume bake needs from a full simulation step.
/// Capped at three floats per voxel, it can wait for a common exposure while
/// the solver moves to the next frame. Its file lives in the job folder.
pub(crate) struct Filtered {
    pub crop: [f32; 4],
    data: Vec<[f32; 3]>,
    input: f64,
}

#[cfg(any(feature = "worker", feature = "author"))]
impl Filtered {
    pub fn write(&self, path: &std::path::Path) -> Result<(), String> {
        use std::io::Write;
        let mut f = std::fs::File::create(path).map_err(|e| e.to_string())?;
        f.write_all(bytemuck::bytes_of(&self.crop))
            .and_then(|()| f.write_all(&self.input.to_ne_bytes()))
            .and_then(|()| f.write_all(bytemuck::cast_slice(&self.data)))
            .map_err(|e| e.to_string())
    }
    pub fn read(path: &std::path::Path, edge: u32) -> Result<Self, String> {
        use std::io::Read;
        let mut file = std::fs::File::open(path)
            .map_err(|e| format!("read volume sample {}: {e}", path.display()))?;
        let n = (edge as usize).pow(3);
        if file.metadata().map_err(|e| e.to_string())?.len() != 24 + 12 * n as u64 {
            return Err("invalid volume sample size".into());
        }
        let mut s = Self {
            crop: [0.; 4],
            input: 0.,
            data: vec![[0.; 3]; n],
        };
        file.read_exact(bytemuck::bytes_of_mut(&mut s.crop))
            .and_then(|()| file.read_exact(bytemuck::bytes_of_mut(&mut s.input)))
            .and_then(|()| file.read_exact(bytemuck::cast_slice_mut(&mut s.data)))
            .map_err(|e| e.to_string())?;
        let side = s.crop[3];
        if !(0.25..=1.).contains(&side)
            || !s.crop[..3].iter().all(|&v| v >= 0. && v + side <= 1.)
            || !(s.input.is_finite() && s.input >= 0.)
            || !s.data.iter().flatten().all(|&v| v.is_finite() && v >= 0.)
        {
            return Err("invalid filtered gas".into());
        }
        Ok(s)
    }
    pub fn levels(&self) -> (f32, f32) {
        self.data
            .iter()
            .fold((0_f32, 0_f32), |(d, f), &[rho, warm, hot]| {
                (d.max(rho), f.max(warm.max(hot)))
            })
    }
}

impl Grid {
    pub fn fit(bounds: Range, settings: Settings) -> Result<Self, String> {
        settings.check()?;
        check_bounds(bounds)?;
        let (lo, hi) = (bounds.0.map(f64::from), bounds.1.map(f64::from));
        let n = f64::from(settings.edge);
        let width =
            (0..3).map(|i| hi[i] - lo[i]).fold(0.0, f64::max) + 2.0 * f64::from(settings.padding);
        let extent = (width * n / (n - 3.0)) as f32;
        let origin = array::from_fn(|i| ((lo[i] + hi[i] - f64::from(extent)) * 0.5) as f32);
        let step = extent / settings.edge as f32;
        if !extent.is_finite()
            || step <= 0.0
            || !step.is_normal()
            || !(settings.density * settings.density_range * step * settings.shadow).is_finite()
            || origin.iter().any(|&x| {
                !(x.is_finite()
                    && (x + extent).is_finite()
                    && x + step > x
                    && x + extent - step < x + extent)
            })
        {
            return Err("Volume bounds do not resolve individual voxels in metres".into());
        }
        Ok(Self {
            edge: settings.edge,
            origin,
            extent,
            extinction: settings.density * settings.density_range,
            emission: settings.emission_range,
            smoke: settings.smoke,
            settings,
        })
    }

    /// The lattice has at least 1.5 clear voxels on each side. Quantize the
    /// bounds outwards for deterministic decoding and cap the resolution ratio
    /// at 4x. Thin solver tails below a millionth shouldn't dominate the fit.
    pub fn focus(&self, v: &Volume) -> Result<[f32; 4], String> {
        let all = [0., 0., 0., 1.];
        let Some((lo, hi)) = occupied(v, 1e-6)? else {
            return Ok(all);
        };
        let inner = Self::fit((lo, hi), self.settings)?;
        let side = ((inner.extent / self.extent * 256.).ceil() + 2.).max(64.) / 256.;
        if side >= 1. {
            return Ok(all);
        }
        let mut crop = [side; 4];
        for (k, c) in crop[..3].iter_mut().enumerate() {
            let center = (inner.origin[k] - self.origin[k] + inner.extent * 0.5) / self.extent;
            *c = ((center - side * 0.5) * 256.)
                .round()
                .clamp(0., (1. - side) * 256.)
                / 256.;
            // In tightly cropped artist bounds, neither reframe nor cut off
            // the filter rim at the edge of the global volume.
            let start = self.origin[k] + *c * self.extent;
            let rim = side * self.extent * 1.5 / self.edge as f32;
            if start + rim > lo[k] || start + side * self.extent - rim < hi[k] {
                return Ok(all);
            }
        }
        Ok(crop)
    }
    pub fn cropped(&self, crop: [f32; 4]) -> Self {
        Self {
            origin: array::from_fn(|k| self.origin[k] + self.extent * crop[k]),
            extent: self.extent * crop[3],
            ..self.clone()
        }
    }
    pub fn frame(&self, volume: &Volume) -> Result<Vec<u8>, String> {
        self.frame_with_stats(volume).map(|(pixels, _)| pixels)
    }

    pub fn frame_with_stats(&self, v: &Volume) -> Result<(Vec<u8>, Statistics), String> {
        let sample = self.reduce(v, [0., 0., 0., 1.])?;
        self.pack(&sample)
    }
    #[cfg(any(feature = "worker", feature = "author"))]
    pub(crate) fn capture(&self, v: &Volume) -> Result<Filtered, String> {
        let crop = if self.settings.follow {
            self.focus(v)?
        } else {
            [0., 0., 0., 1.]
        };
        self.cropped(crop).reduce(v, crop)
    }
    fn reduce(&self, v: &Volume, crop: [f32; 4]) -> Result<Filtered, String> {
        check_frame(v)?;
        if self.edge != self.settings.edge
            || !self.extent.is_finite()
            || self.extent <= 0.0
            || !self.origin.iter().all(|x| x.is_finite())
            || !self.extinction.is_finite()
            || self.extinction < 0.0
            || !(self.extinction * (self.extent / self.edge as f32) * self.settings.shadow)
                .is_finite()
            || !self.emission.is_finite()
            || self.emission <= 0.0
        {
            return Err("Invalid volume grid".into());
        }
        let n = self.edge as usize;
        let step = f64::from(self.extent) / n as f64;
        let ratio = f64::from(v.cell) / step;
        let mut stats = Statistics::default();
        // Working set at 48^3: 1.27 MiB plus the 432 KiB output and two sky planes.
        let mut field = vec![[0.0f32; 3]; n * n * n];
        let heat = Heat::new(&self.settings);
        for (place, cells) in v.places.iter().zip(v.gas.chunks_exact(CELLS)) {
            let spans: [[Span; 8]; 3] = array::from_fn(|axis| {
                let corner = (f64::from(v.origin[axis]) - f64::from(self.origin[axis])) / step
                    - 0.5
                    + f64::from(place[axis]) * f64::from(EDGE) * ratio;
                array::from_fn(|i| {
                    let a = corner + i as f64 * ratio;
                    Span::new(a, a + ratio, n)
                })
            });
            for (i, &g) in cells.iter().enumerate() {
                let [smoke, kelvin, _, flame] = gas(g)?;
                let rho = smoke + flame;
                if rho == 0.0 {
                    continue;
                }
                stats.input += f64::from(rho);
                let x = &spans[0][i % 8];
                let y = &spans[1][i / 8 % 8];
                let z = &spans[2][i / 64];
                if x.end == 0 || y.end == 0 || z.end == 0 {
                    continue;
                }
                // Average radiance, not temperature. A narrow hot flame in
                // a voxel of cool air must still illuminate that voxel.
                let [warm, hot] = if let Some([a, b]) = self.settings.heat {
                    // Filter the heat and its second moment along with the mass.
                    // Averaging temperature alone would dilute hot thin filaments.
                    let h = ((kelvin - a) / (b - a)).clamp(0., 1.).powf(1.7);
                    [rho * h, rho * h * h]
                } else {
                    heat.light(smoke, kelvin, flame)
                };
                for k in z.first..z.end {
                    for j in y.first..y.end {
                        let yz = y.w[j] * z.w[k];
                        let row = (j + k * n) * n;
                        for l in x.first..x.end {
                            let w = x.w[l] * yz;
                            let texel = &mut field[row + l];
                            texel[0] += w * rho;
                            texel[1] += w * warm;
                            texel[2] += w * hot;
                        }
                    }
                }
            }
        }
        Ok(Filtered {
            crop,
            input: stats.input * f64::from(v.cell).powi(3),
            data: field,
        })
    }
    pub(crate) fn pack(&self, sample: &Filtered) -> Result<(Vec<u8>, Statistics), String> {
        let n = self.edge as usize;
        let step = f64::from(self.extent) / n as f64;
        let field = &sample.data;
        let mut stats = Statistics {
            input: sample.input,
            ..Default::default()
        };
        let mut pixels = vec![0; field.len() * 4];
        let max_density = self.settings.density_range;
        let volume = step.powi(3);
        for (i, &[rho, warm, hot]) in field.iter().enumerate() {
            if rho == 0.0 {
                continue;
            }
            let p = &mut pixels[4 * i..4 * i + 4];
            stats.peak = stats.peak.max(rho);
            stats.covered += f64::from(rho) * volume;
            stats.clipped += f64::from((rho - max_density).max(0.0)) * volume;
            let round = if self.settings.dither {
                threshold(i % n, i / n % n, i / (n * n))
            } else {
                0.5
            };
            p[0] = (rho / max_density * 255.0 + round).min(255.0) as u8;
            stats.encoded += f64::from(p[0]) / 255.0 * f64::from(max_density) * volume;
            // Preserve flame colour if highlights exceed the available range.
            stats.radiance = stats.radiance.max(warm).max(hot);
            let limit = self.emission.max(warm).max(hot);
            if limit > self.emission {
                stats.hot_clipped += 1;
            }
            p[2] = byte(warm / limit);
            p[3] = byte(hot / limit);
            if p[0] | p[2] | p[3] != 0 {
                let (lo, hi) = stats.occupied.get_or_insert(([self.edge; 3], [0; 3]));
                for (axis, c) in [i % n, i / n % n, i / (n * n)].into_iter().enumerate() {
                    // The filter leaves the first and last texel clear.
                    lo[axis] = lo[axis].min(c as u32 - 1);
                    hi[axis] = hi[axis].max(c as u32 + 2);
                }
            }
        }
        sky(self, field, &mut pixels);
        Ok((pixels, stats))
    }
}

fn byte(x: f32) -> u8 {
    (255.0 * x.clamp(0.0, 1.0)).round() as u8
}

// A permutation of 0..64 over each 4^3 block. The first split is a
// checkerboard, and all thresholds refer to the grid, never to the frame.
fn threshold(x: usize, y: usize, z: usize) -> f32 {
    let rank =
        |bit: usize| (((x ^ y ^ z) >> bit) & 1) * 4 + (((y ^ z) >> bit) & 1) * 2 + ((z >> bit) & 1);
    ((rank(0) * 8 + rank(1)) as f32 + 0.5) / 64.0
}

struct Heat {
    dark: f32,
    offset: f32,
    strength: f32,
}
impl Heat {
    fn new(s: &Settings) -> Self {
        // Same thick-smoke reflectance conversion as gpu/draw.rs::whiteness.
        let dark = s
            .smoke
            .map(|a| {
                let a = a.clamp(0.0, 0.999);
                (-5.09406 * a + 2.61188 * a * a - 4.31805 * a * a * a).exp()
            })
            .iter()
            .sum::<f32>()
            / 3.0;
        Self {
            dark,
            offset: s.air + s.warmer,
            strength: s.glow * s.density,
        }
    }
    fn light(&self, smoke: f32, excess: f32, flame: f32) -> [f32; 2] {
        if excess < 250.0 || self.strength == 0.0 {
            return [0.0; 2];
        }
        // Wien fit to the Studio black-body red primary, calibrated at
        // 2000 K. Project the chromaticity onto two fire colours in linear
        // RGB. This remains available without linking the GPU worker.
        let t = (excess + self.offset).clamp(500.0, 10_660.0);
        let red = 4.7463 * (23_000.0 * (0.0005 - t.recip())).exp();
        let white = ((t - 1925.0) / 2350.0).clamp(0.0, 1.0);
        let radiance = self.strength * (flame + smoke * self.dark) * red;
        [radiance * (1.0 - white), radiance * white]
    }
}

// Sweep down the sky in O(n^3), with two (X,Z) planes of transmittance.
// Four oblique beams blend adjacent columns to approximate a broad sky.
// Use half a cell at each endpoint, mix transmitted *light*, then encode
// optical depth so the renderer can change the shadow strength.
fn sky(grid: &Grid, field: &[[f32; 3]], out: &mut [u8]) {
    let n = grid.edge as usize;
    let s = &grid.settings;
    if s.shadow == 0.0 || grid.extinction == 0.0 {
        return;
    }
    let full = grid.extinction * (grid.extent / n as f32) * s.shadow;
    let mut above = vec![[1.0f32; 5]; n * n];
    let mut next = above.clone();
    for y in (1..n - 1).rev() {
        for z in 1..n - 1 {
            for x in 1..n - 1 {
                let index = x + n * (y + n * z);
                let at = x + z * n;
                let tau = (field[index][0] / s.density_range).min(1.0) * full;
                let vertical = (-0.5 * tau).exp();
                let diagonal = (-0.5 * 1.25f32.sqrt() * tau).exp();
                let direct = above[at][0] * vertical;
                next[at][0] = direct * vertical;
                let mut cone = 0.0;
                for (k, side) in [at - 1, at + 1, at - n, at + n].into_iter().enumerate() {
                    let ray = (above[at][k + 1] + above[side][k + 1]) * 0.5 * diagonal;
                    next[at][k + 1] = ray * diagonal;
                    cone += 0.25 * ray;
                }
                let visibility = (1.0 - s.spread) * direct + s.spread * cone;
                out[4 * index + 1] = byte(-visibility.max(f32::MIN_POSITIVE).ln() / DEPTH);
            }
        }
        std::mem::swap(&mut above, &mut next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use half::f16;

    fn brick(at: [i32; 3], g: [f32; 4]) -> Volume {
        Volume {
            cell: 1.0,
            places: vec![at],
            gas: vec![g.map(f16::from_f32); CELLS],
            motion: vec![[f16::ZERO; 4]; CELLS],
            ..Volume::default()
        }
    }
    fn settings(edge: u32) -> Settings {
        Settings::new(edge, &Look::default(), 293.0)
    }
    fn metres(s: Settings) -> Grid {
        Grid::fit(([0.0; 3], [s.edge as f32 - 3.0; 3]), s).unwrap()
    }
    fn at(pixels: &[u8], n: usize, x: usize, y: usize, z: usize) -> [u8; 4] {
        let i = 4 * (x + n * (y + n * z));
        pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn focused_gas_tracks_the_source_without_losing_mass_or_clipping_heat() {
        let mut s = settings(48);
        s.follow = true;
        s.heat = Some([500., 1500.]);
        s.emission_range = 1.;
        let full = metres(s);
        let source = brick([2, 0, 2], [0.75, 1500., 0., 0.]);
        let crop = full.focus(&source).unwrap();
        assert_eq!(crop[3], 0.25);
        let grid = full.cropped(crop);
        let (data, stats) = grid.frame_with_stats(&source).unwrap();
        assert!(stats.covered > stats.input * 0.9999);
        assert_eq!(stats.clipped, 0.);
        assert_eq!(stats.hot_clipped, 0);
        // The core is pure 0.75 density at the top of the heat curve.
        // Both moments equal that density before the renderer encodes sqrt.
        let moment = byte(0.75);
        assert!(
            data.chunks_exact(4)
                .any(|c| c[2] == moment && c[3] == moment)
        );
        assert!(
            data.chunks_exact(4)
                .all(|c| c[2] == c[3] && c[0].abs_diff(c[2]) <= 1)
        );
        let clear = brick([2, 0, 2], [0.; 4]);
        assert_eq!(full.focus(&clear).unwrap(), [0., 0., 0., 1.]);
    }
    #[test]
    fn resample_pefluid1_is_x_fastest_with_a_clear_rim() {
        let mut v = brick([-1, 0, 0], [0.0; 4]);
        v.origin = [8., 0., 0.];
        v.gas[2 + 8 * 5 + 64 * 7][0] = f16::from_f32(0.5);
        v.bound();
        let mut wire = vec![];
        v.write(&mut wire).unwrap();
        let v = Volume::read(&wire).unwrap();
        assert_eq!(gas_bounds(&v).unwrap(), Some(([2., 5., 7.], [3., 6., 8.])));
        for n in [24usize, 32, 48] {
            let mut s = settings(n as u32);
            s.dither = false;
            let grid = metres(s);
            let (pix, stats) = grid.frame_with_stats(&v).unwrap();
            assert_eq!(stats.occupied, Some(([2, 5, 7], [6, 9, 11])));
            assert_eq!(pix.len(), 4 * n * n * n);
            assert_eq!(at(&pix, n, 3, 6, 8)[0], 16);
            assert_eq!(at(&pix, n, 4, 7, 9)[0], 16);
            assert_eq!(at(&pix, n, 8, 6, 3)[0], 0);
            assert_eq!(pix.chunks_exact(4).filter(|p| p[0] != 0).count(), 8);
            for (i, p) in pix.chunks_exact(4).enumerate() {
                if [i % n, i / n % n, i / n / n]
                    .iter()
                    .any(|&j| j == 0 || j == n - 1)
                {
                    assert_eq!(p, &[0; 4]);
                }
            }
        }
    }

    #[test]
    fn resample_mass_survives_arbitrary_pitch_and_brick_boundaries() {
        let mut v = brick([0; 3], [0.25, 0., 0., 0.]);
        v.cell = 0.125;
        v.origin = [-3.5, 0.375, 0.625];
        v.places.push([1, 0, 0]);
        v.gas.extend(vec![
            [f16::from_f32(0.75), f16::ZERO, f16::ZERO, f16::ZERO];
            CELLS
        ]);
        v.motion.resize(2 * CELLS, [f16::ZERO; 4]);
        let bounds = gas_bounds(&v).unwrap().unwrap();
        for edge in [24, 32, 48] {
            for padding in [0.0, 0.357, 2.578] {
                let mut s = settings(edge);
                s.padding = padding;
                let grid = Grid::fit(bounds, s).unwrap();
                let (_, report) = grid.frame_with_stats(&v).unwrap();
                assert!((report.input - 1.0).abs() < 1e-9);
                assert!((report.covered - report.input).abs() < 2e-6, "{report:?}");
                assert!((report.encoded - report.input).abs() < 0.004, "{report:?}");
                assert_eq!(report.clipped, 0.0);
            }
        }
    }

    #[test]
    fn resample_does_not_reframe_jump_or_change_exposure_between_frames() {
        let mut v = brick([0; 3], [0.25, 0., 0., 0.]);
        let grid = metres(settings(24));
        let a = grid.frame(&v).unwrap();
        v.time = 0.63;
        v.origin = [8., 0., 0.];
        v.places[0] = [-1, 0, 0];
        assert_eq!(a, grid.frame(&v).unwrap());
        v.origin[0] += 1.;
        let b = grid.frame(&v).unwrap();
        let centroid = |a: &[u8], b: &[u8], t: f64| {
            let mut mass = 0.0;
            let mut weighted = 0.0;
            for (i, (p, q)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
                let w = (1.0 - t) * f64::from(p[0]) + t * f64::from(q[0]);
                mass += w;
                weighted += w * ((i % 24) as f64 - 1.0);
            }
            weighted / mass
        };
        for t in [0.0, 0.125, 0.5, 0.75, 1.0] {
            assert!((centroid(&a, &b, t) - (4.0 + t)).abs() < 0.01);
        }
        let empty = Volume {
            cell: 1.0,
            ..Volume::default()
        };
        assert_eq!(gas_bounds(&empty).unwrap(), None);
        assert_eq!(grid.frame_with_stats(&empty).unwrap().1.occupied, None);
        assert!(grid.frame(&empty).unwrap().iter().all(|&x| x == 0));
    }

    #[test]
    fn resample_sky_integrates_from_above_and_exposes_the_sides() {
        let mut s = settings(24);
        s.density = 1.;
        s.spread = 0.;
        let v = brick([0; 3], [0.5, 0., 0., 0.]);
        let grid = metres(s);
        let direct = grid.frame(&v).unwrap();
        // Half-density smoke from y=0..8. Voxel centres 4 and 8 lie at 3m and 7m.
        assert_eq!(at(&direct, 24, 4, 4, 4)[1], byte(2.5 / 8.));
        assert_eq!(at(&direct, 24, 4, 8, 4)[1], byte(0.5 / 8.));
        assert_eq!(at(&direct, 24, 4, 12, 4), [0; 4]);
        s.spread = 0.8;
        let cone = metres(s).frame(&v).unwrap();
        assert!(at(&cone, 24, 2, 2, 4)[1] < at(&direct, 24, 2, 2, 4)[1]);
        s.shadow = 0.;
        let open = metres(s).frame(&v).unwrap();
        assert!(open.chunks_exact(4).all(|p| p[1] == 0));
        assert!(
            open.chunks_exact(4)
                .zip(direct.chunks_exact(4))
                .all(|(p, q)| p[0] == q[0])
        );
    }

    #[test]
    fn resample_hot_soot_is_filtered_as_light_and_never_as_alpha() {
        let grid = metres(settings(24));
        let sample = |g| at(&grid.frame(&brick([0; 3], g)).unwrap(), 24, 4, 4, 4);
        let cold = sample([0.25, 0., 0., 0.]);
        let orange = sample([0., 1707., 0., 0.25]);
        let white = sample([0., 4400., 0., 0.25]);
        assert_eq!(cold[0], orange[0]);
        assert_eq!(orange[0], white[0]);
        assert_eq!([cold[2], cold[3]], [0, 0]);
        assert!(orange[2] > orange[3] && orange[2] > 20);
        assert!(white[3] > white[2] && white[3] > 200);
        assert_eq!(sample([0., 3000., 0.25, 0.]), [0; 4]);
        let mut v = brick([0; 3], [0.; 4]);
        v.gas[2 + 8 * 2 + 64 * 2] = [0.0, 1800., 0., 1.].map(f16::from_f32);
        let pix = grid.frame(&v).unwrap();
        // The average heat at a covered sample would be below the ignition threshold.
        assert!(at(&pix, 24, 3, 3, 3)[2] > 0);
    }

    #[test]
    fn resample_reports_cropped_and_clamped_gas_without_growing_with_sparse_bounds() {
        let mut v = brick([0; 3], [2., 0., 0., 0.]);
        v.places.push([-1_000_000, 0, 0]);
        v.gas.extend_from_within(..);
        v.motion.extend_from_within(..);
        let grid = metres(settings(24));
        let (_, report) = grid.frame_with_stats(&v).unwrap();
        assert_eq!(report.input, 2048.);
        assert_eq!(report.covered, 1024.);
        assert!(report.clipped > 0.);
        let mut s = settings(24);
        s.density_range = 2.;
        let wide = metres(s);
        assert_eq!(wide.extinction, grid.extinction * 2.);
        assert_eq!(wide.frame_with_stats(&v).unwrap().1.clipped, 0.);
    }

    #[test]
    fn resample_rejects_bad_dimensions_nonfinite_cells_and_duplicate_bricks() {
        let bounds = ([0.; 3], [8.; 3]);
        for n in [0, 1, 16, 31, 49, u32::MAX] {
            assert!(Grid::fit(bounds, settings(n)).is_err());
        }
        let mut bad = settings(24);
        bad.emission_range = f32::NAN;
        assert!(Grid::fit(bounds, bad).is_err());
        assert!(Grid::fit(([1.; 3], [0.; 3]), settings(24)).is_err());
        let grid = metres(settings(24));
        let mut v = brick([0; 3], [0.; 4]);
        v.gas[0][1] = f16::NAN;
        assert!(grid.frame(&v).is_err());
        assert!(gas_bounds(&v).is_err());
        v.gas[0][1] = f16::ZERO;
        v.places.push([0; 3]);
        assert!(grid.frame(&v).is_err());
        v.gas.extend_from_within(..);
        v.motion.extend_from_within(..);
        assert!(grid.frame(&v).is_err());
        v.places[1] = [1, 0, 0];
        v.cell = 0.;
        assert!(grid.frame(&v).is_err());
    }
}
