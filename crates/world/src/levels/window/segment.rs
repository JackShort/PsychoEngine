//! Segment diagnostics use integer offsets from one named cell. No activation,
//! network fetch or remote terrain bake occurs while walking the directory.
use super::*;
use cells::Address;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub from: [f32; 3],
    pub to: [f32; 3],
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Interval {
    pub cell: Cell,
    pub owner: Option<String>,
    pub start: f64,
    pub end: f64,
    pub metres: f64,
    /// Midpoint height is available inside the prepared horizontal window.
    pub ground: Option<f32>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Trace {
    pub origin: Cell,
    pub from: Address,
    pub to: Address,
    pub metres: f64,
    pub intervals: Vec<Interval>,
    pub lookups: usize,
    pub unowned_metres: f64,
}
impl Layout {
    pub fn trace(&self, c: &Config, active: &Project, segment: Segment) -> Result<Trace> {
        let directory = self
            .directory
            .as_ref()
            .ok_or("segment needs a level grid")?;
        let grid = c.cells.as_ref().ok_or("segment needs a level grid")?;
        let origin = *grid
            .origins
            .get(&active.scene.scene)
            .ok_or("unknown cell frame")?;
        let from = Address::new(origin, segment.from, grid.size)?;
        let to = Address::new(origin, segment.to, grid.size)?;
        let size = f64::from(grid.size);
        let a = glam::DVec3::from_array(segment.from.map(f64::from));
        let b = glam::DVec3::from_array(segment.to.map(f64::from));
        let metres = a.distance(b);
        if metres == 0. {
            return Err("segment endpoints must be distinct".into());
        }
        let mut cuts = vec![0., 1.];
        for axis in 0..3 {
            let lo = from.cell[axis].min(to.cell[axis]);
            let hi = from.cell[axis].max(to.cell[axis]);
            let count = lo.abs_diff(hi) as usize;
            if cuts.len() + count > 514 {
                return Err("segment exceeds 512 cell-plane crossings".into());
            }
            for i in 1..=count {
                let offset = i64::from(lo) - i64::from(origin[axis]) + i as i64;
                let t = ((offset as f64 - 0.5) * size - a[axis]) / (b[axis] - a[axis]);
                if t > 0. && t < 1. {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_unstable_by(f64::total_cmp);
        cuts.dedup();
        let mut intervals = Vec::with_capacity(cuts.len() - 1);
        let mut unowned_metres = 0.;
        for split in cuts.windows(2) {
            let (start, end) = (split[0], split[1]);
            let p = a.lerp(b, (start + end) * 0.5);
            let mut cell = origin;
            for i in 0..3 {
                cell[i] = origin[i]
                    .checked_add((p[i] / size + 0.5).floor() as i32)
                    .ok_or("cell address overflow")?;
            }
            let owner = directory.name(cell).map(str::to_owned);
            let length = (end - start) * metres;
            if owner.is_none() {
                unowned_metres += length;
            }
            let terrain = active.game.terrain();
            let ground = (cell == origin
                || terrain.cell_patch.is_some()
                    && cell[1] == origin[1]
                    && cells::distance(origin, cell) <= 1)
                .then(|| terrain.height(p.x as f32, p.z as f32));
            intervals.push(Interval {
                cell,
                owner,
                start,
                end,
                metres: length,
                ground,
            });
        }
        Ok(Trace {
            origin,
            from,
            to,
            metres,
            lookups: intervals.len(),
            unowned_metres,
            intervals,
        })
    }
}
