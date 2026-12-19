//! Goals in another level. Only one level is loaded, so a route to a place
//! in another one runs as far as the loaded space goes: across the side of
//! the cell that faces the destination, or to an authored exit. There the
//! follower holds and reports which level takes it on. The game script
//! performs the swap. The same goal then resolves in the new level.
use super::*;
use crate::levels::cells;

/// Where the loaded level sits among the others.
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame<'a> {
    pub level: Option<&'a str>,
    /// The grid the levels share, if they are cells of one world.
    pub grid: Option<&'a cells::Grid>,
}
const NAMES: [&str; 4] = ["-x", "-z", "+x", "+z"];

/// Sides of the navigation bounds, in the order −x, −z, +x, +z.
const SIDES: [(usize, i32); 4] = [(0, -1), (2, -1), (0, 1), (2, 1)];
/// The unknown distance beyond the edge counts double, so a follower
/// crosses the loaded level instead of waiting where it came in.
const BEYOND: u32 = 2;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Leave {
    pub level: String,
    /// An authored exit point, used in place of the edge of the bounds.
    pub exit: Option<Point>,
    /// The destination in the frame of the loaded level.
    pub toward: Point,
    /// The level beyond each side that faces the destination.
    pub sides: [Option<String>; 4],
    /// Half the width of a cell, where the levels share a grid.
    pub half: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Handoff {
    /// The level to enter next. With a cell grid it adjoins this one.
    pub level: String,
    pub exit: Point,
    /// Straight distance still to go, metres, where the frames share a grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f32>,
}

impl<'a> Frame<'a> {
    pub fn of(stage: &'a crate::Stage) -> Self {
        let level = stage.level.as_ref();
        Self {
            level: level.map(|c| c.id.as_str()),
            grid: level.and_then(|c| c.cells.as_ref()).map(|plan| &plan.grid),
        }
    }
    /// The level a follower is handed to on each side of this one.
    pub fn exits(&self) -> Option<Value> {
        let (grid, origin) = (self.grid?, *self.grid?.origins.get(self.level?)?);
        let mut out = serde_json::Map::new();
        for (slot, (axis, step)) in SIDES.into_iter().enumerate() {
            out.insert(NAMES[slot].into(), json!(beside(grid, origin, axis, step)));
        }
        Some(json!({"level":self.level,"size":grid.size,"sides":out}))
    }
}
fn beside(grid: &cells::Grid, origin: cells::Cell, axis: usize, step: i32) -> Option<&str> {
    let mut next = origin;
    next[axis] = origin[axis].checked_add(step)?;
    grid.origins.iter().find(|(_, cell)| **cell == next).map(|(id, _)| id.as_str())
}
impl Frame<'_> {
    pub(super) fn leave(
        &self,
        level: Option<&str>,
        exit: Option<Point>,
        to: Point,
    ) -> Result<Option<Leave>> {
        let Some(level) = level else {
            if exit.is_some() {
                return Err("a navigation exit needs toLevel, the level it leads to".into());
            }
            return Ok(None);
        };
        let active = self.level.ok_or("navigate toLevel needs play.levels")?;
        if level == active {
            return Ok(None);
        }
        if !valid_id(level) || exit.is_some_and(|p| !finite(p)) {
            return Err("navigate expects a level ID in toLevel and a finite exit point".into());
        }
        let mut out = Leave {
            level: level.into(),
            exit,
            toward: exit.unwrap_or(to),
            sides: Default::default(),
            half: None,
        };
        let Some(grid) = self.grid else {
            if exit.is_none() {
                return Err("without a cell grid a goal in another level needs an exit".into());
            }
            return Ok(Some(out));
        };
        let target = *grid
            .origins
            .get(level)
            .ok_or_else(|| format!("unknown navigation level {level}"))?;
        let origin = *grid.origins.get(active).ok_or("the loaded level has no cell")?;
        // Subtract the integer cells before converting to metres.
        let size = f64::from(grid.size);
        let mut v = [0f64; 3];
        for i in 0..3 {
            v[i] = (i64::from(target[i]) - i64::from(origin[i])) as f64 * size + f64::from(to[i]);
        }
        // Only the direction matters far away. Keep the point in the frame.
        let far = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let scale = if far > 9000. { 9000. / far } else { 1. };
        if exit.is_none() {
            out.toward = v.map(|x| (x * scale) as f32);
        }
        out.half = Some(grid.size as f32 * 0.5);
        for (slot, (axis, step)) in SIDES.into_iter().enumerate() {
            let ahead = i64::from(target[axis]) - i64::from(origin[axis]);
            if ahead.signum() == i64::from(step) {
                out.sides[slot] = beside(grid, origin, axis, step).map(str::to_owned);
            }
        }
        Ok(Some(out))
    }
}

impl Leave {
    /// Start a search to the authored exit, or to the best open side.
    pub(super) fn search(
        &self,
        v: &live::View<'_>,
        from: Point,
    ) -> Result<std::result::Result<search::Search, live::Block>> {
        match self.exit {
            Some(exit) => search::Search::new(v, from, exit),
            None => {
                let open = [0, 1, 2, 3].map(|i| self.sides[i].is_some());
                search::Search::leave(v, from, self.toward, open, self.half)
            }
        }
    }
    /// What the follower reports once it stands at the end of its route.
    pub(super) fn handoff(&self, layer: &bake::Layer, at: Point) -> Option<Handoff> {
        let remaining = (self.exit.is_none() || self.sides.iter().any(Option::is_some))
            .then(|| (Vec3::from(self.toward) - Vec3::from(at)).length());
        if self.exit.is_some() {
            return Some(Handoff { level: self.level.clone(), exit: at, remaining });
        }
        let gaps = layer.margins(at);
        let mut best = None::<(f32, usize)>;
        for side in 0..4 {
            if self.sides[side].is_some()
                && gaps[side] < layer.fringe(side, self.half)
                && best.is_none_or(|(d, _)| gaps[side] < d)
            {
                best = Some((gaps[side], side));
            }
        }
        let level = self.sides[best?.1].clone()?;
        Some(Handoff { level, exit: at, remaining })
    }
}

impl bake::Layer {
    /// Distance from a point to each side of the navigation bounds.
    fn margins(&self, at: Point) -> [f32; 4] {
        let [l, n, h, b] = self.grid.bounds;
        [at[0] - l, at[2] - n, h - at[0], b - at[2]]
    }
    /// How close to a side of the bounds a cell has left the level: past
    /// the side of the grid cell where the bounds reach beyond it, and in
    /// any case in the last row the bake accepts.
    fn fringe(&self, side: usize, half: Option<f32>) -> f32 {
        let last = self.profile.radius + self.profile.padding + self.grid.spacing[side % 2] + 0.001;
        let [l, n, h, b] = self.grid.bounds;
        half.map_or(last, |half| last.max([-l, -n, h, b][side] - half))
    }
    /// Whether a cell lies on an open side of the loaded space.
    pub(super) fn frontier(&self, cell: Cell, open: [bool; 4], half: Option<f32>) -> bool {
        let gaps = self.margins(self.spans[cell as usize].at);
        (0..4).any(|side| open[side] && gaps[side] < self.fringe(side, half))
    }
}

/// The search state of a route that leaves the loaded level.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Leaving {
    pub toward: Point,
    pub open: [bool; 4],
    pub half: Option<f32>,
    /// The best exit closed so far: its total cost, then the cell.
    pub best: Option<(u32, Cell)>,
}
impl Leaving {
    /// Offer a closed cell as the exit. A cell that has left the level is
    /// where a route ends, so the search does not go on from it.
    pub(super) fn offer(&mut self, layer: &bake::Layer, cell: Cell, cost: u32) -> bool {
        if !layer.frontier(cell, self.open, self.half) {
            return false;
        }
        let beyond = graph::mm(layer.spans[cell as usize].at, self.toward).saturating_mul(BEYOND);
        let total = cost.saturating_add(beyond);
        if self.best.is_none_or(|best| (total, cell) < best) {
            self.best = Some((total, cell));
        }
        true
    }
}
