//! Integer-addressed world cells and explicitly scheduled distant activity.
//! A branch can keep small mission clocks resident without retaining other
//! scenes' physics, navigation or actor storage. No network/GPU timing enters
//! these records. Positions never pass through a global f32 coordinate.
use super::*;

pub type Cell = [i32; 3];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub cell: Cell,
    pub local: [f32; 3],
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Grid {
    /// Width of a cell in metres. The local half-open interval on each axis
    /// is [-size/2, size/2). Origins name the centres of level-local frames.
    pub size: u32,
    pub origins: Map<String, Cell>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain: Option<window::Tiles>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<window::Visibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collision: Option<window::Collision>,
    #[serde(default)]
    pub focus: Option<String>,
    #[serde(default)]
    pub prefetch: Option<Prefetch>,
    #[serde(default)]
    pub rates: Rates,
    #[serde(default)]
    pub tracks: Map<String, Track>,
    /// Automatic streaming of live cells around focus actors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<super::stream::Config>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Prefetch {
    pub distance: f32,
    pub release: f32,
    pub linger_ticks: u32,
    pub max_bytes: u32,
}
impl Default for Prefetch {
    fn default() -> Self {
        Self {
            distance: 8.,
            release: 14.,
            linger_ticks: 24,
            max_bytes: 16 << 20,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Rates {
    pub neighbor_ticks: u32,
    pub distant_ticks: u32,
    pub neighbor_radius: u32,
}
impl Default for Rates {
    fn default() -> Self {
        Self {
            neighbor_ticks: 15,
            distant_ticks: 120,
            neighbor_radius: 1,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    #[default]
    Always,
    Unloaded,
    Resident,
}
fn one() -> i32 {
    1
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Track {
    pub entity: String,
    #[serde(default)]
    pub from: i32,
    pub to: i32,
    #[serde(default = "one")]
    pub step: i32,
    pub every_ticks: u32,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub paused: bool,
}
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Command {
    Pause,
    Resume,
    Restart,
}
/// Validated metadata only. The owner level of each track is derived from
/// the ordinary scene hierarchy instead of being duplicated in source.
#[derive(Clone, Debug)]
pub struct Plan {
    pub grid: Grid,
    pub origin: Cell,
    pub neighbors: Vec<String>,
    pub owners: Map<String, String>,
}

const LOCAL_LIMIT: f32 = 10_000.;
fn valid_size(size: u32) -> Result<()> {
    if !(8..=2048).contains(&size) {
        return Err("cells.size must be 8–2048 metres".into());
    }
    Ok(())
}
impl Address {
    pub fn new(cell: Cell, local: [f32; 3], size: u32) -> Result<Self> {
        valid_size(size)?;
        let s = f64::from(size);
        let mut out = Self { cell, local };
        for i in 0..3 {
            let x = f64::from(local[i]);
            if !x.is_finite() || x.abs() > f64::from(LOCAL_LIMIT) {
                return Err("cell offset must be finite and within 10000 m".into());
            }
            let n = ((x + s * 0.5) / s).floor() as i32;
            out.cell[i] = cell[i].checked_add(n).ok_or("cell address overflow")?;
            out.local[i] = (x - f64::from(n) * s) as f32;
        }
        Ok(out)
    }

    /// Express the same position relative to another origin. Subtract the
    /// integers before converting to metres, even for opposite i32 extremes.
    pub fn relative(&self, origin: Cell, size: u32) -> Result<[f32; 3]> {
        valid_size(size)?;
        let mut result = [0.; 3];
        for (i, v) in result.iter_mut().enumerate() {
            let d = i64::from(self.cell[i]) - i64::from(origin[i]);
            let x = d as f64 * f64::from(size) + f64::from(self.local[i]);
            if !x.is_finite() || x.abs() > f64::from(LOCAL_LIMIT) {
                return Err(
                    "rebased point exceeds the 10000 m local frame. Supply an arrival placement"
                        .into(),
                );
            }
            *v = x as f32;
        }
        Ok(result)
    }
}

pub fn distance(a: Cell, b: Cell) -> u32 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

impl Grid {
    pub fn rebase(&self, old: &str, next: &str, point: [f32; 3]) -> Result<[f32; 3]> {
        let from = *self.origins.get(old).ok_or("unknown source cell")?;
        let to = *self.origins.get(next).ok_or("unknown destination cell")?;
        Address::new(from, point, self.size)?.relative(to, self.size)
    }
    pub fn neighbors(&self, id: &str) -> Vec<&str> {
        let Some(&origin) = self.origins.get(id) else {
            return vec![];
        };
        self.origins
            .iter()
            .filter(|(_, pos)| distance(**pos, origin) == 1)
            .map(|(k, _)| k.as_str())
            .collect()
    }
    pub(super) fn validate(
        &self,
        p: &Project,
        config: &Config,
        owners: &Map<String, Option<String>>,
    ) -> Result<()> {
        valid_size(self.size)?;
        if self.origins.keys().ne(config.scenes.keys())
            || self.origins.values().collect::<Set<_>>().len() != self.origins.len()
        {
            return Err(
                "cells.origins needs one unique integer XYZ address for every level".into(),
            );
        }
        if let Some(id) = &self.focus {
            let e = p
                .by_id(id)
                .ok_or_else(|| format!("unknown cell focus {id}"))?;
            if !config.shared.contains(id)
                || (e.components.driver.is_none() && e.components.body.is_none())
            {
                return Err(format!(
                    "cell focus {id} must be a shared Driver or Body root"
                ));
            }
        }
        if let Some(h) = self.prefetch {
            if !(0.01..=self.size as f32).contains(&h.distance)
                || !(h.distance..=self.size as f32 * 2.).contains(&h.release)
                || h.linger_ticks > 3600
                || !(1024..=(64 << 20)).contains(&h.max_bytes)
            {
                return Err("cells.prefetch expects distance 0.01–size, release distance–2×size, lingerTicks 0–3600 and maxBytes 1 KiB–64 MiB".into());
            }
        }
        let r = self.rates;
        if !(1..=3600).contains(&r.neighbor_ticks)
            || !(r.neighbor_ticks..=3600).contains(&r.distant_ticks)
            || !(1..=128).contains(&r.neighbor_radius)
        {
            return Err("cells.rates requires 1 <= neighborTicks <= distantTicks <= 3600 and neighborRadius 1–128".into());
        }
        if let Some(s) = &self.stream {
            s.validate(p, config, self)?;
        }
        if self.tracks.len() > 64 {
            return Err("at most 64 persistent activity tracks".into());
        }
        for (id, t) in &self.tracks {
            if !label(id) || owners.get(&t.entity).and_then(Option::as_ref).is_none() {
                return Err(format!(
                    "track {id} needs a valid ID and one level-owned entity"
                ));
            }
            if t.step == 0
                || t.from == t.to
                || (t.to > t.from) != (t.step > 0)
                || !(1..=86400).contains(&t.every_ticks)
            {
                return Err(format!(
                    "track {id} needs a nonzero step toward its target and everyTicks from 1 to 86400"
                ));
            }
        }
        Ok(())
    }
}

impl Plan {
    pub(super) fn new(grid: &Grid, owners: &Map<String, Option<String>>, level: &str) -> Self {
        // Layout::new checks all scene addresses and track ownership first.
        let tracks = grid
            .tracks
            .iter()
            .map(|(id, t)| (id.clone(), owners[&t.entity].clone().unwrap()))
            .collect();
        Self {
            grid: grid.clone(),
            origin: grid.origins[level],
            neighbors: grid
                .neighbors(level)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            owners: tracks,
        }
    }
    fn schedule(&self, key: &str) -> (&'static str, u32, bool) {
        let owner = &self.owners[key];
        let home = self.grid.origins.get(owner).copied().or_else(|| super::stream::parse(owner)).unwrap_or(self.origin);
        let d = distance(self.origin, home);
        let r = self.grid.rates;
        let enabled = match self.grid.tracks[key].scope {
            Scope::Always => true,
            Scope::Resident => d == 0,
            Scope::Unloaded => d != 0,
        };
        if d == 0 {
            ("resident", 1, enabled)
        } else if d <= r.neighbor_radius {
            ("neighbor", r.neighbor_ticks, enabled)
        } else {
            ("distant", r.distant_ticks, enabled)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Clock {
    value: i32,
    phase: u32,
    paused: bool,
    settled: u32,
    due: Option<u32>,
    completed_at: Option<u32>,
    updates: u32,
}
impl Clock {
    fn new(track: &Track, tick: u32) -> Self {
        Self {
            value: track.from,
            phase: 0,
            paused: track.paused,
            settled: tick,
            due: None,
            completed_at: None,
            updates: 0,
        }
    }
    fn steps(&self, t: &Track) -> u64 {
        u64::from(self.value.abs_diff(t.to)).div_ceil(u64::from(t.step.unsigned_abs()))
    }
    fn schedule(&mut self, track: &Track, cadence: u32, active: bool) {
        self.due = if self.paused || self.completed_at.is_some() || !active {
            None
        } else {
            // A target deadline is exact even when the coarsest batch would
            // normally skip it. All arithmetic stays in the integer tick domain.
            let left = self.steps(track) * u64::from(track.every_ticks) - u64::from(self.phase);
            Some(
                self.settled
                    .saturating_add(left.min(u64::from(cadence)) as u32),
            )
        };
    }
    fn settle(&mut self, t: &Track, tick: u32) -> Result<bool> {
        let elapsed = tick
            .checked_sub(self.settled)
            .ok_or("cell clock moved backwards")?;
        self.settled = tick;
        if elapsed == 0 || self.due.is_none() {
            return Ok(false);
        }
        self.updates = self.updates.saturating_add(1);
        let accrued = u64::from(elapsed) + u64::from(self.phase);
        let increments = accrued / u64::from(t.every_ticks);
        if increments >= self.steps(t) {
            self.completed_at = Some(tick);
            self.value = t.to;
            self.phase = 0;
            self.due = None;
            return Ok(true);
        }
        self.phase = (accrued % u64::from(t.every_ticks)) as u32;
        // The target clamp above proves the intermediate result is still
        // between two valid i32 endpoints, even for a descending clock.
        self.value = (i64::from(self.value) + i64::from(t.step) * increments as i64) as i32;
        Ok(false)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Hint {
    to: String,
    since: u32,
    last_near: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Storage {
    tick: u32,
    origin: Cell,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) continuous_camera: bool,
    focus: Address,
    hint: Option<Hint>,
    due: Option<u32>,
    clocks: Map<String, Clock>,
}
impl Storage {
    pub(super) fn new(plan: &Plan) -> Self {
        let clocks = plan
            .grid
            .tracks
            .iter()
            .map(|(k, s)| (k.clone(), Clock::new(s, 0)))
            .collect();
        let mut s = Self {
            tick: 0,
            origin: plan.origin,
            continuous_camera: false,
            focus: Address {
                cell: plan.origin,
                local: [0.; 3],
            },
            hint: None,
            due: None,
            clocks,
        };
        s.schedule(plan);
        s
    }
    fn schedule(&mut self, plan: &Plan) {
        self.due = None;
        for (id, clock) in &mut self.clocks {
            let (_, cadence, active) = plan.schedule(id);
            clock.schedule(&plan.grid.tracks[id], cadence, active);
            if let Some(at) = clock.due {
                self.due = Some(at.min(self.due.unwrap_or(at)))
            }
        }
    }
    fn advance(
        &mut self,
        plan: &Plan,
        tick: u32,
        commands: &Map<String, Command>,
        step: &mut Step,
    ) -> Result<()> {
        if self.tick.checked_add(1) != Some(tick) {
            return Err("cell schedule does not match simulation tick".into());
        }
        self.tick = tick;
        if commands.is_empty() && self.due.is_none_or(|due| due > tick) {
            return Ok(());
        }
        for id in commands.keys() {
            if !self.clocks.contains_key(id) {
                return Err(format!("unknown distant track {id}"));
            }
        }
        for (id, clock) in &mut self.clocks {
            let command = commands.get(id);
            if command.is_none() && clock.due.is_none_or(|due| due > tick) {
                continue;
            }
            let t = &plan.grid.tracks[id];
            if clock.settle(t, tick)? {
                let data = json!({"track":id,"entity":t.entity,"level":plan.owners[id],"value":clock.value});
                step.events.push(Event::new(
                    tick,
                    "level.trackCompleted",
                    None,
                    None,
                    None,
                    &data.to_string(),
                ));
            }
            if let Some(c) = command {
                match c {
                    Command::Pause => clock.paused = true,
                    Command::Resume => clock.paused = false,
                    Command::Restart => {
                        *clock = Clock::new(t, tick);
                        clock.paused = false;
                    }
                }
                let kind = match c {
                    Command::Pause => "level.trackPaused",
                    Command::Resume => "level.trackResumed",
                    Command::Restart => "level.trackRestarted",
                };
                step.events
                    .push(Event::new(tick, kind, None, None, None, id));
            }
        }
        self.schedule(plan);
        Ok(())
    }
    pub(super) fn transfer(&self, old: &Plan, next: &Plan, at: u32) -> Result<Self> {
        if self.tick.checked_add(1) != Some(at)
            || old.grid != next.grid
            || old.owners != next.owners
        {
            return Err("cell transfer needs a compatible catalog and tick".into());
        }
        let mut out = self.clone();
        out.origin = next.origin;
        out.hint = None;
        // Flush partial batches through the last outgoing tick. The first
        // destination frame sees all earned progress before it can run rules.
        for (id, clock) in &mut out.clocks {
            if clock.settle(&old.grid.tracks[id], self.tick)? {
                return Err("missed a distant mission deadline".into());
            }
        }
        out.schedule(next);
        Ok(out)
    }
    /// A streamed frame moved its origin. Clocks keep their progress.
    pub(crate) fn recenter(&mut self, origin: Cell) {
        self.origin = origin;
        self.hint = None;
    }
    pub fn prefetch(&self) -> Option<&str> {
        self.hint.as_ref().map(|h| h.to.as_str())
    }
    pub(super) fn summary(&self) -> Value {
        json!({"origin":self.origin,"focus":self.focus,"tick":self.tick,
            "warm":self.prefetch(),"since":self.hint.as_ref().map(|h|h.since),
            "nextUpdate":self.due})
    }
    pub(super) fn view(&self, plan: &Plan) -> Value {
        let mut rows = serde_json::Map::new();
        for (id, clock) in &self.clocks {
            let t = &plan.grid.tracks[id];
            let (mode, rate, enabled) = plan.schedule(id);
            let mut row = json!(clock);
            row["entity"] = json!(t.entity);
            row["level"] = json!(plan.owners[id]);
            row["target"] = json!(t.to);
            row["everyTicks"] = json!(t.every_ticks);
            row["mode"] = json!(mode);
            row["cadence"] = json!(rate);
            row["running"] = json!(enabled && !clock.paused && clock.completed_at.is_none());
            rows.insert(id.clone(), row);
        }
        Value::Object(rows)
    }
}

/// Ray-box entry in the local frame. Inputs to this test are neighboring
/// cell offsets, never absolute world coordinates.
fn entry(from: [f64; 3], d: [f64; 3], half: f64) -> Option<f64> {
    let mut near = 0.0f64;
    let mut far = f64::INFINITY;
    for i in 0..3 {
        if d[i].abs() < 1e-12 {
            if from[i].abs() > half {
                return None;
            }
        } else {
            let a = (-half - from[i]) / d[i];
            let b = (half - from[i]) / d[i];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
    }
    (near < far).then_some(near)
}

impl Storage {
    fn update_hint(&mut self, plan: &Plan, local: [f32; 3]) -> Result<()> {
        let grid = &plan.grid;
        let prior = self.focus.relative(plan.origin, grid.size)?;
        self.focus = Address::new(plan.origin, local, grid.size)?;
        let Some(limit) = grid.prefetch else {
            return Ok(());
        };
        let d = std::array::from_fn(|i| f64::from(local[i]) - f64::from(prior[i]));
        let speed2 = d.iter().map(|v| v * v).sum::<f64>();
        let moving = speed2 > 1e-12;
        let half = f64::from(grid.size) * 0.5;
        let mut candidate: Option<(&str, f64)> = None;
        let mut retain = false;
        for name in &plan.neighbors {
            let cell = grid.origins[name];
            let pos: [f64; 3] = std::array::from_fn(|i| {
                f64::from(local[i])
                    - (i64::from(cell[i]) - i64::from(plan.origin[i])) as f64 * f64::from(grid.size)
            });
            let gap2 = pos
                .iter()
                .map(|v| (v.abs() - half).max(0.).powi(2))
                .sum::<f64>();
            if let Some(current) = self.hint.as_mut().filter(|h| h.to == *name) {
                if !moving && gap2 <= f64::from(limit.distance).powi(2) {
                    current.last_near = self.tick;
                }
                retain = gap2 <= f64::from(limit.release).powi(2)
                    && self.tick.saturating_sub(current.last_near) <= limit.linger_ticks;
            }
            if !moving {
                continue;
            }
            if let Some(time) = entry(pos, d, half) {
                let range2 = speed2 * time * time;
                if range2 <= f64::from(limit.distance).powi(2)
                    && candidate.is_none_or(|(_, x)| range2 < x)
                {
                    candidate = Some((name, range2))
                }
            }
        }
        if let Some((target, _)) = candidate {
            if let Some(current) = self.hint.as_mut().filter(|h| h.to == target) {
                current.last_near = self.tick;
            } else {
                self.hint = Some(Hint {
                    to: target.into(),
                    since: self.tick,
                    last_near: self.tick,
                });
            }
        } else if !retain {
            self.hint = None;
        }
        Ok(())
    }
}

fn focus(game: &Arcade, plan: &Plan) -> Result<[f32; 3]> {
    if let Some(key) = &plan.grid.focus {
        let pose = game.poses.get(key).ok_or("cell focus actor missing")?;
        if game
            .sdk
            .as_ref()
            .is_some_and(|s| !s.members.contains_key(key))
        {
            return Err("cell focus actor must remain active".into());
        }
        Ok(pose.translation)
    } else {
        Ok(game.camera.eye)
    }
}

impl Arcade {
    /// Install the initial focus or reset the local origin after a transfer.
    pub(crate) fn center_cells(&mut self, stage: &Stage) -> Result<()> {
        let Some(plan) = stage.level.as_ref().and_then(|s| s.cells.as_ref()) else {
            return Ok(());
        };
        let local = focus(self, plan)?;
        let storage = self
            .level
            .as_mut()
            .and_then(|l| l.cells.as_mut())
            .ok_or("missing cell state")?;
        storage.focus = Address::new(plan.origin, local, plan.grid.size)?;
        Ok(())
    }
    pub(crate) fn advance_cells(
        &mut self,
        stage: &Stage,
        tick: u32,
        commands: &Map<String, Command>,
        step: &mut Step,
    ) -> Result<()> {
        let Some(plan) = stage.level.as_ref().and_then(|s| s.cells.as_ref()) else {
            if !commands.is_empty() {
                return Err("distant commands need a level cell grid".into());
            }
            return Ok(());
        };
        let local = focus(self, plan)?;
        let level = self.level.as_mut().ok_or("missing active level")?;
        let storage = level.cells.as_mut().ok_or("missing cell state")?;
        storage.advance(plan, tick, commands, step)?;
        if plan.grid.stream.is_some() {
            storage.focus = Address::new(plan.origin, local, plan.grid.size)?;
            return self.advance_stream(stage, tick, step);
        }
        storage.update_hint(plan, local)?;
        if level.pending.is_some() {
            storage.hint = None;
        }
        Ok(())
    }
}
