//! A 3×3 ground window with one additional sample for normals. Both sides of
//! a handoff evaluate the same integer-addressed samples, even near i32 limits.
use super::*;
use crate::{Landform, mix, terrain::HeightField};

#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Tiles {
    /// Intervals per cell edge. Power-of-two subdivision preserves spacing.
    pub segments: u32,
    pub seed: u32,
    /// Optional metre amplitude of the continuous, globally addressed hills.
    pub relief: f32,
    /// Maximum height discrepancy between occupied tiles, before welding.
    pub max_seam: f32,
    /// Optional metre amplitude of broad ridges spanning two to eight cells.
    #[serde(skip_serializing_if = "is_zero")]
    pub ridges: f32,
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
impl Default for Tiles {
    fn default() -> Self {
        Self {
            segments: 32,
            seed: 83,
            relief: 0.,
            max_seam: 0.02,
            ridges: 0.,
        }
    }
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub origin: Cell,
    pub size: u32,
    pub segments: u32,
    pub seed: u32,
    pub spacing: f32,
    pub samples: u32,
    pub shared_samples: u32,
    pub max_gap: f32,
    pub owners: Map<String, [i32; 2]>,
    /// Cells per edge of the patch: 3 for a level window, more for a region.
    #[serde(skip_serializing_if = "three")]
    pub span: u32,
    /// Metres that the layer of these cells lies above the frame that asks for heights.
    #[serde(skip)]
    pub lift: f32,
    /// The ground past the patch. Without it, the samples at the edge go on outward.
    #[serde(skip)]
    pub(crate) beyond: Beyond,
    /// Graphics uses the originating tile's colors, even outside the central
    /// cell. Trails are sampled to the same spacing as collision and meshes.
    #[serde(skip)]
    colors: Vec<[u32; 2]>,
    #[serde(skip)]
    trails: Option<Arc<[u16]>>,
}
/// Asks a streamed world for the ground that a patch doesn't hold. Every answer follows from the
/// catalogue, like the patch itself, so it takes no part in a comparison.
#[derive(Clone, Default)]
pub(crate) struct Beyond(pub Option<std::sync::Weak<crate::levels::stream::World>>);
impl PartialEq for Beyond {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl std::fmt::Debug for Beyond {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "World" } else { "Edge" })
    }
}
fn three(v: &u32) -> bool {
    *v == 3
}
pub(crate) fn rgb(s: &str) -> u32 {
    u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0xffffff)
}
fn key(v: i64) -> u32 {
    mix(v as u32) ^ mix((v >> 32) as u32).rotate_left(13)
}
pub(crate) fn noise(x: i64, z: i64, period: i64, seed: u32) -> f32 {
    let (i, j) = (x.div_euclid(period), z.div_euclid(period));
    let blend = |i: i64| {
        let t = i.rem_euclid(period) as f32 / period as f32;
        t * t * (3. - 2. * t)
    };
    let u = blend(x);
    let v = blend(z);
    let random =
        |x: i64, z: i64| (mix(key(x) ^ key(z).rotate_left(17) ^ seed) >> 8) as f32 / 16_777_216.;
    let row = |j| random(i, j) * (1. - u) + random(i + 1, j) * u;
    row(j) * (1. - v) + row(j + 1) * v
}
/// Palette slot of a cell offset, including the outer ring of normals.
fn slot(span: u32, dx: i32, dz: i32) -> usize {
    let r = span as i32 / 2 + 1;
    let w = span as i32 + 2;
    ((dz.clamp(-r, r) + r) * w + dx.clamp(-r, r) + r) as usize
}

impl Tiles {
    pub(super) fn validate(&self, p: &Project, c: &Config, grid: &Grid) -> Result<()> {
        if !self.segments.is_power_of_two()
            || !(8..=128).contains(&self.segments)
            || !(0.25..=128.).contains(&(grid.size as f32 / self.segments as f32))
            || !(0.0..=32.).contains(&self.relief)
            || !(0.0..=64.).contains(&self.ridges)
            || !(0.0..=10.).contains(&self.max_seam)
        {
            return Err("cells.terrain uses 8, 16, 32, 64 or 128 segments, spacing 0.25–128 m, relief 0–32 m, ridges 0–64 m and maxSeam 0–10 m".into());
        }
        for id in c.scenes.keys() {
            let t = source(p, c, id);
            if matches!(t.form, Landform::Valley | Landform::Void) {
                return Err(format!(
                    "{id}: cells.terrain requires flat, hills or island ground"
                ));
            }
            t.validate().map_err(|e| format!("{id}.terrain: {e}"))?;
        }
        Ok(())
    }

    /// Catch mismatched authored borders during a cheap dry run, before any
    /// navigation, renderer or player needs to prepare the full height patch.
    pub(in crate::levels) fn validate_seams(self, p: &Project, c: &Config, g: &Grid) -> Result<()> {
        let step = g.size as f32 / self.segments as f32;
        let half = g.size as f32 * 0.5;
        for (name, &cell) in &g.origins {
            let a = source(p, c, name);
            for next in g.neighbors(name) {
                if next <= name.as_str() {
                    continue;
                }
                let other = g.origins[next];
                if cell[1] != other[1] {
                    continue;
                }
                let b = source(p, c, next);
                let dx = other[0] - cell[0];
                let dz = other[2] - cell[2];
                let end = if dx != 0 && dz != 0 { 0 } else { self.segments };
                for k in 0..=end {
                    let coord = |d| {
                        if d == 0 {
                            k as f32 * step - half
                        } else {
                            d as f32 * half
                        }
                    };
                    let x = coord(dx);
                    let z = coord(dz);
                    let gap = (a.height(x, z) - b.height(coord(-dx), coord(-dz))).abs();
                    if gap > self.max_seam {
                        return Err(format!(
                            "terrain seam {name} ↔ {next} at {name} local [{x}, {z}] differs by {gap:.4} m (maxSeam {})",
                            self.max_seam
                        ));
                    }
                }
            }
        }
        Ok(())
    }
    pub(in crate::levels) fn build(
        self,
        p: &Project,
        c: &Config,
        dir: &Directory,
        g: &Grid,
        id: &str,
    ) -> Result<Terrain> {
        let lookup = |cell: Cell| dir.name(cell).map(|name| (name, source(p, c, name)));
        let mut result = source(p, c, id).clone();
        self.patch(p.game.terrain(), g.size, g.origins[id], 3, id, lookup, &mut result)?;
        Ok(result)
    }
    /// One sample lattice of `span` x `span` cells around `origin`, plus a
    /// one-sample border. `lookup` names the owner and terrain of a cell.
    /// Every sample depends only on its global lattice address, so two
    /// patches agree exactly wherever they overlap.
    pub(crate) fn patch<'a>(
        self,
        base: &Terrain,
        size: u32,
        origin: Cell,
        span: u32,
        id: &str,
        lookup: impl Fn(Cell) -> Option<(&'a str, &'a Terrain)>,
        result: &mut Terrain,
    ) -> Result<()> {
        let n = self.segments as i32;
        let width = span as i32 * n + 3;
        let mid = width / 2;
        let reach = span as i32 / 2 + 1;
        let step = size as f32 / n as f32;
        let mut owners = Map::new();
        let ring = (span + 2) as usize;
        let mut colors = vec![[rgb(&base.turf), rgb(&base.beach)]; ring * ring];
        // Resolve addresses once, not per height sample. The extra ring only
        // contributes to boundary vertices and their normal estimates.
        let mut sources = vec![None; ring * ring];
        let mut paint = false;
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let (Some(x), Some(z)) = (origin[0].checked_add(dx), origin[2].checked_add(dz))
                else {
                    continue;
                };
                let Some((name, terrain)) = lookup([x, origin[1], z]) else {
                    continue;
                };
                sources[slot(span, dx, dz)] = Some((name, terrain));
                colors[slot(span, dx, dz)] = [rgb(&terrain.turf), rgb(&terrain.beach)];
                paint |= !terrain.paths.is_empty();
                if dx.abs() < reach && dz.abs() < reach {
                    owners.insert(name.to_owned(), [dx, dz]);
                }
            }
        }
        let mut patch = Patch {
            origin,
            size,
            segments: self.segments,
            spacing: step,
            seed: self.seed,
            samples: (width * width) as u32,
            shared_samples: 0,
            max_gap: 0.,
            owners,
            span,
            lift: 0.,
            beyond: Beyond::default(),
            colors,
            trails: None,
        };
        let mut cm = Vec::with_capacity(patch.samples as usize);
        let mut paths = paint.then(|| Vec::with_capacity(patch.samples as usize));
        for j in -mid..=mid {
            let (z, z0) = address(j, n);
            for i in -mid..=mid {
                let (x, x0) = address(i, n);
                let mut sum = 0.;
                let mut count = 0;
                let mut lo = (f32::INFINITY, "");
                let mut hi = (f32::NEG_INFINITY, "");
                let mut trail = 255f32;
                for dz in z0..=z {
                    for dx in x0..=x {
                        let Some((name, t)) = sources[slot(span, dx, dz)] else {
                            continue;
                        };
                        let px = (i - dx * n) as f32 * step;
                        let pz = (j - dz * n) as f32 * step;
                        let h = t.height(px, pz);
                        if h < lo.0 {
                            lo = (h, name);
                        }
                        if h > hi.0 {
                            hi = (h, name);
                        }
                        sum += h;
                        count += 1;
                        if !t.paths.is_empty() {
                            trail = trail.min(t.road(px, pz));
                        }
                    }
                }
                if count > 1 {
                    let gap = hi.0 - lo.0;
                    if gap > self.max_seam {
                        return Err(format!(
                            "terrain seam {} ↔ {} at {id} local [{}, {}] differs by {:.4} m (maxSeam {})",
                            lo.1,
                            hi.1,
                            i as f32 * step,
                            j as f32 * step,
                            gap,
                            self.max_seam
                        ));
                    }
                    patch.max_gap = patch.max_gap.max(gap);
                    patch.shared_samples += 1;
                }
                let h = if count == 0 {
                    base.elevation
                } else {
                    sum / count as f32
                };
                cm.push(self.finish(h, patch.global(i, j)));
                if let Some(path) = &mut paths {
                    path.push((trail * 256.).round() as u16);
                }
            }
        }
        patch.trails = paths.map(Arc::from);
        result.field = Some(HeightField {
            origin: [-(mid as f32) * step; 2],
            columns: width as usize,
            rows: width as usize,
            spacing: step,
            cm,
        });
        result.cell_patch = Some(Box::new(patch));
        result.form = Landform::Flat;
        result.elevation = 0.;
        result.brushes.clear();
        result.validate()
    }
    /// Add the globally addressed relief and quantize to signed centimetres.
    pub(crate) fn finish(self, mut h: f32, [x, z]: [i64; 2]) -> i16 {
        if self.relief > 0. {
            h += self.relief
                * (noise(x, z, 16, self.seed) * 1.35
                    + noise(x, z, 8, self.seed ^ 771) * 0.50
                    + noise(x, z, 4, self.seed ^ 23) * 0.15
                    - 1.);
        }
        if self.ridges > 0. {
            let n = i64::from(self.segments);
            h += self.ridges
                * (noise(x, z, 8 * n, self.seed ^ 0x51ed) * 1.4
                    + noise(x, z, 4 * n, self.seed ^ 0x2b7e) * 0.45
                    + noise(x, z, 2 * n, self.seed ^ 0x0d3a) * 0.15
                    - 1.);
        }
        (h.clamp(-327.67, 327.67) * 100.).round() as i16
    }
}
/// Canonical owner and first incident owner. Interior samples have one owner,
/// shared corners have four. Summation order is stable under origin changes.
pub(crate) fn address(i: i32, n: i32) -> (i32, i32) {
    let h = i + n / 2;
    let k = h.div_euclid(n);
    (k, k - i32::from(h.rem_euclid(n) == 0))
}
/// Opposite corners (0,0) and (1,1) form the diagonal of each ground
/// quad. Evaluate those exact triangles instead of a bilinear surrogate.
fn triangle(u: f32, v: f32, at: impl Fn(usize, usize) -> f32) -> f32 {
    let (top, bottom) = (at(0, 0), at(1, 1));
    if u >= v {
        top * (1. - u) + at(1, 0) * (u - v) + bottom * v
    } else {
        top * (1. - v) + at(0, 1) * (v - u) + bottom * u
    }
}
impl Patch {
    pub(crate) fn global(&self, i: i32, j: i32) -> [i64; 2] {
        [
            i64::from(self.origin[0]) * i64::from(self.segments) + i64::from(i),
            i64::from(self.origin[2]) * i64::from(self.segments) + i64::from(j),
        ]
    }
    /// Include neighbor palettes and painted trail samples in render cache keys.
    pub fn appearance(&self) -> String {
        crate::fingerprint(&(&self.colors, self.trails.as_deref()))
    }
    /// Inputs are integer lattice offsets around the active origin.
    pub fn colors(&self, i: i32, j: i32) -> (u32, u32, f32) {
        let n = self.segments as i32;
        let [gx, gz] = self.global(i, j);
        let k = 0.67 * noise(gx, gz, 8, self.seed ^ 151) + 0.33 * noise(gx, gz, 2, self.seed ^ 177);
        let [turf, beach] = self.colors[slot(self.span, address(i, n).0, address(j, n).0)];
        (turf, beach, k)
    }

    fn sample(&self, x: f32, z: f32, at: impl Fn(usize) -> f32) -> f32 {
        let width = (self.segments * self.span) as usize + 3;
        let axis = |p: f32| {
            let q = (f64::from(p) / f64::from(self.spacing) + (width / 2) as f64)
                .clamp(0., (width - 1) as f64);
            let ix = (q as usize).min(width - 2);
            (ix, (q - ix as f64) as f32)
        };
        let (i, u) = axis(x);
        let (j, v) = axis(z);
        let a = j * width + i;
        triangle(u, v, |i, j| at(a + j * width + i))
    }
    /// The height past the patch in centimetres, on the same lattice.
    fn past(&self, x: f32, z: f32) -> Option<f32> {
        let edge = ((self.segments * self.span) / 2 + 1) as f32 * self.spacing;
        if x.abs() <= edge && z.abs() <= edge || !(x + z).is_finite() {
            return None;
        }
        let world = self.beyond.0.as_ref()?.upgrade()?;
        let axis = |p: f32| {
            let q = f64::from(p) / f64::from(self.spacing);
            (q.floor() as i32, (q - q.floor()) as f32)
        };
        let ((i, u), (j, v)) = (axis(x), axis(z));
        let quad = world.quad(self.global(i, j), self.origin[1]);
        Some(triangle(u, v, |i, j| f32::from(quad[i + 2 * j])))
    }
    pub(crate) fn height(&self, field: &HeightField, x: f32, z: f32) -> f32 {
        let height = self.past(x, z).unwrap_or_else(|| self.sample(x, z, |i| f32::from(field.cm[i]))) * 0.01;
        if self.lift == 0. { height } else { height + self.lift }
    }
    pub(crate) fn road(&self, x: f32, z: f32) -> f32 {
        self.trails.as_ref().map_or(255., |trail| {
            self.sample(x, z, |i| f32::from(trail[i])) / 256.
        })
    }
}
