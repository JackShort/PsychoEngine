//! Read-only terrain samples. The timeline supplies integer cell offsets, never a
//! world-space float accumulator. Reusing a row gives the same bits as a cold seek.
use super::{Map, Resource, Result};
use serde::{Deserialize, Serialize};

pub const MAX_CELLS: u64 = 16_777_216;
pub const MAX_PROJECT_CELLS: u64 = 4 * MAX_CELLS;
const MAX_OFFSET: i32 = 8_388_608;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OriginChannel {
    pub id: String,
    #[serde(default)]
    pub offset_bytes: u32,
    #[serde(default)]
    pub format: OriginFormat,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OriginFormat {
    #[default]
    I32,
    F32,
}

impl OriginChannel {
    pub(super) fn check(&self, channels: &Map<String, u32>) -> Result<()> {
        let max = *channels
            .get(&self.id)
            .ok_or("unknown terrain originChannel")?;
        if self.offset_bytes % 4 != 0
            || self.offset_bytes.checked_add(8).is_none_or(|end| end > max)
        {
            return Err(
                "terrain originChannel requires two aligned words inside the declared channel"
                    .into(),
            );
        }
        Ok(())
    }

    fn word(&self, bytes: [u8; 4]) -> Result<i32> {
        let n = match self.format {
            OriginFormat::I32 => i32::from_le_bytes(bytes),
            OriginFormat::F32 => {
                let n = f32::from_le_bytes(bytes);
                if !n.is_finite() || n.trunc() != n {
                    return Err("terrain originChannel requires finite whole cell offsets".into());
                }
                n as i32
            }
        };
        if !(-MAX_OFFSET..=MAX_OFFSET).contains(&n) {
            return Err("terrain originChannel exceeds +/-8388608 cells".into());
        }
        Ok(n)
    }

    fn read(&self, data: &[u8]) -> Result<[i32; 2]> {
        // An explicit empty publication retires the entire offset, as on spawn.
        if data.is_empty() {
            return Ok([0; 2]);
        }
        let pair = data
            .get(self.offset_bytes as usize..)
            .and_then(|b| b.first_chunk::<8>())
            .ok_or("terrain originChannel publication does not contain both words")?;
        let [a, b, c, d, e, f, g, h] = *pair;
        Ok([self.word([a, b, c, d])?, self.word([e, f, g, h])?])
    }
}

#[derive(Clone, Copy)]
struct Grid {
    base: [i32; 2],
    size: [usize; 2],
    spacing_mm: u32,
    missing: Option<i32>,
}

impl Grid {
    fn from_resource(r: &Resource) -> Result<Self> {
        let Resource::Terrain {
            origin,
            extent,
            spacing_mm,
            missing_elevation_mm,
            ..
        } = *r
        else {
            return Err("expected a terrain resource".into());
        };
        if origin.iter().any(|v| v.unsigned_abs() > 1_000_000)
            || !(1..=100_000).contains(&spacing_mm)
            || !extent.iter().all(|x| (2..=1024).contains(x))
        {
            return Err(
                "terrain needs a 2..1024 grid, origin within 1000 km and spacing in 1..100000 mm"
                    .into(),
            );
        }
        if r.moving_cells() > MAX_CELLS {
            return Err(format!("moving terrain exceeds {MAX_CELLS} cells"));
        }
        Ok(Self {
            base: origin,
            size: extent.map(|v| v as usize),
            spacing_mm,
            missing: missing_elevation_mm,
        })
    }
    fn point(&self, x: i32, z: i32) -> [f32; 2] {
        let step = self.spacing_mm as f32 * 0.001;
        [
            self.base[0] as f32 + x as f32 * step,
            self.base[1] as f32 + z as f32 * step,
        ]
    }
    fn offset(&self, source: &OriginChannel, data: &[u8]) -> Result<[i32; 2]> {
        let offset = source.read(data)?;
        for (base, cell) in self.base.into_iter().zip(offset) {
            let mm = i64::from(base) * 1000 + i64::from(cell) * i64::from(self.spacing_mm);
            if mm.unsigned_abs() > 1_000_000_000 {
                return Err("terrain originChannel moves the origin beyond 1000 km".into());
            }
        }
        Ok(offset)
    }
    /// Move the overlapping rectangle as one contiguous span. Stray end-of-row
    /// words are always in an exposed strip, overwritten by the loop below.
    fn fill(
        &self,
        t: &crate::Terrain,
        dst: &mut [f32],
        previous: Option<[i32; 2]>,
        next: [i32; 2],
    ) -> usize {
        if previous == Some(next) {
            return 0;
        }
        let [width, height] = self.size;
        let mut keep_x = 0..0;
        let mut keep_z = 0..0;
        if let Some(old) = previous {
            let dx = (next[0] - old[0]) as isize;
            let dz = (next[1] - old[1]) as isize;
            if dx.unsigned_abs() < width && dz.unsigned_abs() < height {
                let shift = dz * width as isize + dx;
                if shift >= 0 {
                    dst.copy_within(shift as usize.., 0);
                } else {
                    let end = dst.len() - shift.unsigned_abs();
                    dst.copy_within(..end, shift.unsigned_abs());
                }
                let overlap = |d: isize, n: usize| (-d).max(0) as usize..n - d.max(0) as usize;
                keep_x = overlap(dx, width);
                keep_z = overlap(dz, height);
            }
        }
        let missing = self
            .missing
            .filter(|_| !t.has_ground())
            .map(|mm| (f64::from(mm) / 1000.) as f32);
        for (z, row) in dst.chunks_exact_mut(width).enumerate() {
            let keep = if keep_z.contains(&z) {
                keep_x.clone()
            } else {
                0..0
            };
            for x in (0..keep.start).chain(keep.end..width) {
                let [wx, wz] = self.point(next[0] + x as i32, next[1] + z as i32);
                row[x] = missing.unwrap_or_else(|| t.height(wx, wz));
            }
        }
        dst.len() - keep_x.len() * keep_z.len()
    }
}

impl Resource {
    pub(super) fn check_grid(&self) -> Result<()> {
        Grid::from_resource(self).map(|_| ())
    }
    pub fn moving_cells(&self) -> u64 {
        if matches!(
            self,
            Self::Terrain {
                origin_channel: Some(_),
                ..
            }
        ) {
            self.bytes() / 4
        } else {
            0
        }
    }
    /// Static samples or the base grid before the first publication.
    pub fn terrain_heights(&self, t: &crate::Terrain) -> Result<Vec<f32>> {
        let grid = Grid::from_resource(self)?;
        let mut out = vec![0.; grid.size[0] * grid.size[1]];
        grid.fill(t, &mut out, None, [0, 0]);
        Ok(out)
    }
    pub fn terrain_window(&self) -> Result<TerrainWindow> {
        let Self::Terrain {
            origin_channel: Some(source),
            ..
        } = self
        else {
            return Err("expected a moving terrain resource".into());
        };
        Ok(TerrainWindow {
            source: source.clone(),
            grid: Grid::from_resource(self)?,
            cells: None,
            heights: Vec::new(),
        })
    }
}

/// Validation is shared by the simulation's publish barrier and the player.
/// The simulation never allocates the height cache.
pub struct TerrainWindow {
    source: OriginChannel,
    grid: Grid,
    cells: Option<[i32; 2]>,
    heights: Vec<f32>,
}
impl TerrainWindow {
    pub fn source(&self) -> &OriginChannel {
        &self.source
    }
    pub fn cells(&self) -> Option<[i32; 2]> {
        self.cells
    }
    pub fn origin(&self) -> Option<[f32; 2]> {
        self.cells.map(|[x, z]| self.grid.point(x, z))
    }
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }
    pub(crate) fn validate(&self, data: &[u8]) -> Result<[i32; 2]> {
        self.grid.offset(&self.source, data)
    }
    /// Count the cells sampled this call. A nonzero change requires one upload.
    pub fn update(&mut self, t: &crate::Terrain, data: &[u8]) -> Result<usize> {
        let next = self.validate(data)?;
        if self.cells == Some(next) {
            return Ok(0);
        }
        self.heights
            .resize(self.grid.size[0] * self.grid.size[1], 0.);
        let count = self.grid.fill(t, &mut self.heights, self.cells, next);
        self.cells = Some(next);
        Ok(count)
    }
}
