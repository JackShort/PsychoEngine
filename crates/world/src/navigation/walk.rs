//! Lean 3D walk-navigation schema DTOs and runtime host seam (`WalkNavHost`).
//!
//! All floor baking, stacked-span polygon merging, incremental A*, local
//! velocity-obstacle avoidance, jump/drop/climb/volume traversal, runtime
//! rebaking, and tiled streaming assembly live in the Tier-1 `pe-navigation`
//! plugin crate (`plugins/navigation`), which registers its runtime via
//! [`register_walk_nav_host`] inside `pe_navigation::register_sim()`.
use crate::levels::cells;
use crate::physics::CharacterMove;
use crate::typed_json::TypedJson;
use crate::{BodyAction, Physics, Project, Result, Terrain, valid_id};
use glam::{Vec2, Vec3, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

const MISSING_HOST: &str = "navigation requires the pe-navigation plugin to be registered";

pub type Point = [f32; 3];
pub type Cell = u32;
pub const MAX_EXPANSIONS: usize = usize::MAX / 2;

fn horizontal(p: Point) -> Vec2 {
    vec2(p[0], p[2])
}
fn dist(a: Point, b: Point) -> f32 {
    (horizontal(a) - horizontal(b)).length()
}
fn finite(p: Point) -> bool {
    p.iter().all(|x| x.is_finite() && x.abs() <= 100_000.)
}
fn enabled() -> bool {
    true
}
fn cell() -> f32 {
    0.5
}
fn width() -> f32 {
    1.5
}
fn budget() -> usize {
    768
}
fn tolerance() -> f32 {
    0.1
}
fn columns() -> usize {
    32
}
fn standard(n: &usize) -> bool {
    *n == columns()
}
fn profiles() -> BTreeMap<String, Profile> {
    BTreeMap::from([("walk".into(), Profile::default())])
}
fn profile_default() -> String {
    "walk".into()
}
fn speed() -> f32 {
    3.
}
fn acceptance() -> f32 {
    0.04
}
fn priority() -> f32 {
    1.
}
fn standard_f32(v: &f32) -> bool {
    *v == 1.
}
fn zero_f32(v: &f32) -> bool {
    *v == 0.
}
fn proof_ticks() -> u32 {
    360
}
fn proof_stride() -> u32 {
    20
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Avoidance {
    pub enabled: bool,
    pub horizon: f32,
    pub range: f32,
    pub neighbors: usize,
}
impl Default for Avoidance {
    fn default() -> Self {
        Self {
            enabled: true,
            horizon: 1.,
            range: 3.,
            neighbors: 8,
        }
    }
}
impl Avoidance {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if !(0.1..=5.).contains(&self.horizon)
            || !(0.25..=20.).contains(&self.range)
            || !(1..=16).contains(&self.neighbors)
        {
            return Err(
                "avoidance expects horizon 0.1–5 s, range 0.25–20 m and 1–16 neighbors".into(),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Traversal {
    pub jump_distance: f32,
    pub jump_height: f32,
    pub drop_height: f32,
    pub climb_height: f32,
    pub air_speed: f32,
    pub climb_speed: f32,
    pub gravity: f32,
    pub jump_cost: f32,
    pub drop_cost: f32,
    pub climb_cost: f32,
}
impl Default for Traversal {
    fn default() -> Self {
        Self {
            jump_distance: 0.,
            jump_height: 0.,
            drop_height: 0.,
            climb_height: 0.,
            air_speed: 4.,
            climb_speed: 1.5,
            gravity: 9.81,
            jump_cost: 1.,
            drop_cost: 0.5,
            climb_cost: 2.,
        }
    }
}
impl Traversal {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=12.).contains(&self.jump_distance)
            || !(0.0..=4.).contains(&self.jump_height)
            || !(0.0..=8.).contains(&self.drop_height)
            || !(0.0..=8.).contains(&self.climb_height)
            || !(0.5..=18.).contains(&self.air_speed)
            || !(0.1..=6.).contains(&self.climb_speed)
            || !(1.0..=60.).contains(&self.gravity)
            || [self.jump_cost, self.drop_cost, self.climb_cost]
                .iter()
                .any(|c| !(0.0..=1000.).contains(c))
        {
            return Err("traversal expects jumpDistance 0–12 m, jumpHeight 0–4 m, dropHeight and climbHeight 0–8 m, airSpeed 0.5–18 m/s, climbSpeed 0.1–6 m/s, gravity 1–60 m/s² and costs 0–1000 m".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Medium {
    #[default]
    Walk,
    Fly,
    Swim,
}
impl Medium {
    pub fn is_walk(&self) -> bool {
        *self == Self::Walk
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Volume {
    pub cell: f32,
    pub floor: f32,
    pub ceiling: f32,
    pub clearance: f32,
}
impl Default for Volume {
    fn default() -> Self {
        Self {
            cell: 1.,
            floor: 0.,
            ceiling: 8.,
            clearance: 0.1,
        }
    }
}
impl Volume {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn levels(&self) -> usize {
        ((self.ceiling - self.floor) / self.cell).ceil().max(1.) as usize
    }
    pub fn validate(&self) -> Result<()> {
        if !(0.25..=8.).contains(&self.cell)
            || !(-10000.0..=10000.).contains(&self.floor)
            || !(-10000.0..=10000.).contains(&self.ceiling)
            || self.ceiling - self.floor < self.cell * 0.5
            || self.levels() > 64
            || !(0.0..=10.).contains(&self.clearance)
        {
            return Err("volume expects cell 0.25–8 m, floor below ceiling, at most 64 levels and clearance 0–10 m".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub bounds: [f32; 4],
    #[serde(default = "cell")]
    pub cell: f32,
    #[serde(default = "profiles")]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub blockers: Vec<String>,
    #[serde(default = "budget")]
    pub expansions_per_tick: usize,
    #[serde(default, skip_serializing_if = "Avoidance::is_default")]
    pub avoidance: Avoidance,
    #[serde(default = "columns", skip_serializing_if = "standard")]
    pub rebake_per_tick: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub radius: f32,
    pub height: f32,
    pub step_height: f32,
    pub max_slope_degrees: f32,
    pub padding: f32,
    pub support_radius: Option<f32>,
    pub wade_depth: Option<f32>,
    pub terrain: bool,
    pub layer: u32,
    pub mask: u32,
    #[serde(skip_serializing_if = "Traversal::is_default")]
    pub traversal: Traversal,
    #[serde(skip_serializing_if = "Medium::is_walk")]
    pub medium: Medium,
    #[serde(skip_serializing_if = "Volume::is_default")]
    pub volume: Volume,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            radius: 0.3,
            height: 1.8,
            step_height: 0.3,
            max_slope_degrees: 45.,
            padding: 0.015,
            support_radius: None,
            wade_depth: None,
            terrain: true,
            layer: 1,
            mask: u32::MAX,
            traversal: Traversal::default(),
            medium: Medium::Walk,
            volume: Volume::default(),
        }
    }
}
impl Profile {
    pub fn validate(&self) -> Result<()> {
        // Clearance is a cast of the body's own shape, so a giant costs what a person does.
        if !(0.025..=30.).contains(&self.radius)
            || !(2. * self.radius..=100.).contains(&self.height)
            || !(0.0..=2.).contains(&self.step_height)
            || !(0.0..=80.).contains(&self.max_slope_degrees)
            || !(0.0..=0.5).contains(&self.padding)
            || self
                .support_radius
                .is_some_and(|n| !(0.0..=self.radius).contains(&n))
            || self.layer == 0
            || self.wade_depth.is_some_and(|n| !(0.0..=100.).contains(&n))
        {
            return Err("expected radius 0.025–30 m, height ≥ diameter through 100 m, stepHeight 0–2 m, maxSlopeDegrees 0–80, padding 0–0.5 m, supportRadius 0 through radius, wadeDepth 0–100 m and a nonzero layer".into());
        }
        if !self.medium.is_walk() {
            self.volume.validate()?;
        }
        self.traversal.validate()
    }
    pub fn controller(&self, displacement: Point) -> CharacterMove {
        CharacterMove {
            displacement,
            step_height: self.step_height,
            snap_distance: (self.step_height + 0.035).clamp(0.08, 2.),
            max_slope_degrees: self.max_slope_degrees,
            carry: true,
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Passage,
    Door,
    Platform,
    Jump,
    Drop,
    Climb,
    Ladder,
}
impl Kind {
    pub fn hop(self) -> bool {
        matches!(self, Self::Jump | Self::Drop | Self::Climb | Self::Ladder)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ride {
    pub board: Point,
    pub exit: Point,
    #[serde(default = "tolerance")]
    pub tolerance: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Link {
    pub id: String,
    #[serde(default)]
    pub kind: Kind,
    pub from: Point,
    pub to: Point,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub ride: Option<Ride>,
    #[serde(default = "width")]
    pub width: f32,
    #[serde(default = "enabled")]
    pub bidirectional: bool,
    #[serde(default)]
    pub extra_cost: f32,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let [x, z, r, b] = self.bounds;
        if !(0.05..=64.).contains(&self.cell)
            || self.expansions_per_tick == 0
            || !self.bounds.iter().all(|v| v.is_finite())
            || r - x < self.cell
            || b - z < self.cell
            || self.profiles.is_empty()
        {
            return Err("navigation needs finite [minX,minZ,maxX,maxZ] bounds, cell 0.05–64 m, at least 1 profile, and expansionsPerTick >= 1".into());
        }
        self.avoidance.validate()?;
        for (name, profile) in &self.profiles {
            if !valid_id(name) {
                return Err(format!("invalid navigation profile {name}"));
            }
            profile.validate().map_err(|e| format!("{name}: {e}"))?;
        }
        let in_bounds = |p: Point| p[0] >= x && p[0] <= r && p[2] >= z && p[2] <= b;
        let mut ids = BTreeSet::new();
        for l in &self.links {
            if !valid_id(&l.id)
                || !ids.insert(&l.id)
                || !finite(l.from)
                || !finite(l.to)
                || !in_bounds(l.from)
                || !in_bounds(l.to)
                || (Vec3::from(l.from) - Vec3::from(l.to)).length() < 0.05
                || !(0.05..=30.).contains(&l.width)
                || !(0.0..=1000.).contains(&l.extra_cost)
                || matches!(l.kind, Kind::Door | Kind::Platform) != l.body.is_some()
                || l.kind == Kind::Drop && l.bidirectional
                || l.body.as_ref().is_some_and(|id| !valid_id(id))
                || l.ride.as_ref().is_some_and(|rd| {
                    l.kind != Kind::Platform
                        || !finite(rd.board)
                        || !finite(rd.exit)
                        || !(0.01..=1.).contains(&rd.tolerance)
                        || dist(rd.board, l.from) > 5.
                        || dist(rd.exit, l.to) > 5.
                })
                || l.ride.is_none()
                    && (!(0.05..=32.).contains(&dist(l.from, l.to))
                        || (l.from[1] - l.to[1]).abs() > 8.)
            {
                return Err(format!(
                    "invalid navigation link {}: check id, landings, width, cost, body and platform docks. A drop is one way and needs bidirectional false",
                    l.id
                ));
            }
        }
        let mut names = BTreeSet::new();
        if self
            .blockers
            .iter()
            .any(|v| !valid_id(v) || !names.insert(v))
        {
            return Err("blockers need unique body IDs".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Clear,
    Blocked,
    Edge,
    Portal,
    Link,
    Closed,
    Path,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Preview {
    pub profile: String,
    pub actor: Option<String>,
    pub from: Option<Point>,
    pub to: Option<Point>,
    pub budget: Option<usize>,
    pub ceiling: Option<f32>,
    /// Give every clear point. A picture leaves them all out when there are too many.
    #[serde(skip)]
    pub every_point: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    #[serde(default = "profile_default")]
    pub profile: String,
    #[serde(default)]
    pub from: Option<Point>,
    #[serde(default)]
    pub actor: Option<String>,
    pub to: Point,
    #[serde(default)]
    pub budget: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Point>,
    /// Name the polygons on the way. In cells that are new, those of the whole
    /// region are made for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub polygons: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ticket {
    pub mesh_revision: String,
    pub navigation_revision: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    pub cells: Vec<Cell>,
    pub links: BTreeMap<usize, u16>,
    pub to: Point,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Check {
    pub ticket: Ticket,
    #[serde(default)]
    pub from_index: usize,
}

crate::refill!(Goal { profile, to, speed, acceptance, cell, avoid, priority, look_ahead, partial, budget, to_level, exit });

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Goal {
    #[serde(default = "profile_default")]
    pub profile: String,
    pub to: Point,
    #[serde(default = "speed")]
    pub speed: f32,
    #[serde(default = "acceptance")]
    pub acceptance: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<[i32; 3]>,
    #[serde(default = "enabled", skip_serializing_if = "Clone::clone")]
    pub avoid: bool,
    #[serde(default = "priority", skip_serializing_if = "standard_f32")]
    pub priority: f32,
    /// How far along the route the follower aims, in metres. At 0 it walks from cell centre to cell
    /// centre. Above it cuts corners where the body has room, and a point it passes at a distance
    /// counts as passed, as a body with momentum needs.
    #[serde(default, skip_serializing_if = "zero_f32")]
    pub look_ahead: f32,
    /// Go to the nearest place that can be reached when the goal itself can't.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Point>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    pub tick: u32,
    pub id: String,
    pub action: BodyAction,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proof {
    pub actor: String,
    pub goal: Goal,
    #[serde(default = "proof_ticks")]
    pub ticks: u32,
    #[serde(default = "proof_stride")]
    pub stride: u32,
    #[serde(default)]
    pub changes: Vec<Action>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Frame<'a> {
    pub level: Option<&'a str>,
    pub grid: Option<&'a cells::Grid>,
}

const SIDE_NAMES: [&str; 4] = ["-x", "-z", "+x", "+z"];
const SIDE_STEPS: [(usize, i32); 4] = [(0, -1), (2, -1), (0, 1), (2, 1)];

fn beside(grid: &cells::Grid, origin: cells::Cell, axis: usize, step: i32) -> Option<&str> {
    let mut next = origin;
    next[axis] = origin[axis].checked_add(step)?;
    grid.origins
        .iter()
        .find(|(_, cell)| **cell == next)
        .map(|(id, _)| id.as_str())
}

impl<'a> Frame<'a> {
    pub fn of(stage: &'a crate::Stage) -> Self {
        let level = stage.level.as_ref();
        Self {
            level: level.map(|c| c.id.as_str()),
            grid: level.and_then(|c| c.cells.as_ref()).map(|plan| &plan.grid),
        }
    }
    pub fn exits(&self) -> Option<Value> {
        let (grid, origin) = (self.grid?, *self.grid?.origins.get(self.level?)?);
        let mut out = serde_json::Map::new();
        for (slot, (axis, step)) in SIDE_STEPS.into_iter().enumerate() {
            out.insert(
                SIDE_NAMES[slot].into(),
                json!(beside(grid, origin, axis, step)),
            );
        }
        Some(json!({"level":self.level,"size":grid.size,"sides":out}))
    }
}

pub trait WalkNavProbeHandle<'a> {
    fn path_cost(&self, to: Point, budget: usize) -> Result<(Option<f32>, usize, bool)>;
}

pub trait WalkMeshHandle: Send + Sync + std::fmt::Debug {
    fn as_any(&self) -> &dyn Any;
    fn config(&self) -> &Config;
    fn revision(&self) -> &str;
    fn snap(&self, profile: &str, point: Point, max_radius: f32) -> Result<Option<Point>>;
    fn new_probe<'a>(
        &'a self,
        terrain: &'a Terrain,
        physics: &'a Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
    ) -> Result<Box<dyn WalkNavProbeHandle<'a> + 'a>>;
    fn route(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        request: &Request,
        limit: usize,
    ) -> Result<Value>;
    fn route_in(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        request: &Request,
        limit: usize,
        frame: &Frame<'_>,
    ) -> Result<Value>;
    fn check(&self, terrain: &Terrain, physics: &Physics, check: &Check) -> Result<Value>;
    fn prove(
        &self,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        clock: u32,
        proof: &Proof,
    ) -> Result<Value>;
    fn overlay(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        q: &Preview,
        line: &mut dyn FnMut(Mark, Point, Point),
    ) -> Result<Value>;
    fn regions(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
        window: (usize, usize),
    ) -> Result<Value>;
    fn page(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        table: &str,
        window: (usize, usize),
    ) -> Result<Value>;
    fn inspect(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        source: bool,
    ) -> Result<Value>;
}

pub trait WalkAgentsHandle: Send + Sync + std::fmt::Debug {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn clone_box(&self) -> Box<dyn WalkAgentsHandle>;
    fn eq_handle(&self, other: &dyn WalkAgentsHandle) -> bool;
    fn to_typed_json(&self) -> Result<TypedJson>;
    fn report(&self, id: &str) -> Option<Value>;
    fn inspect(&self, id: &str) -> Option<Value>;
    fn details(
        &self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        id: &str,
    ) -> Result<Option<Value>>;
    fn summary(&self) -> Value;
    fn mesh<'a>(&'a self, base: &'a Mesh) -> &'a Mesh;
    fn shift(&mut self, delta: Point);
    fn forget(&mut self, id: &str);
    fn query_with_water(
        &mut self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
        frame: &Frame<'_>,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Value>;
    fn travel_with_water(
        &mut self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
        frame: &Frame<'_>,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<BTreeMap<String, CharacterMove>>;
}

pub trait WalkTileHandle: Send + Sync + std::fmt::Debug {
    fn as_any(&self) -> &dyn Any;
    fn side(&self) -> u32;
    fn digest(&self) -> &str;
    fn spans(&self) -> usize;
    fn bytes(&self) -> usize;
    fn seams(&self) -> usize;
    fn valid_cache(&self, config: &Config, size: u32) -> bool;
    fn to_json_bytes(&self) -> Result<Vec<u8>>;
}

pub trait WalkNavHost: Send + Sync {
    fn bake_with_water(
        &self,
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Box<dyn WalkMeshHandle>>;
    fn from_project_with_plugins(
        &self,
        p: &Project,
        plugins: &crate::plugin::PluginRegistry,
    ) -> Result<Option<Arc<Mesh>>>;
    fn new_agents(&self) -> Box<dyn WalkAgentsHandle>;
    fn deserialize_agents(&self, value: Value) -> Result<Box<dyn WalkAgentsHandle>>;
    fn bake_tile(
        &self,
        config: &Config,
        size: u32,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        y_range: [f32; 2],
    ) -> Result<Box<dyn WalkTileHandle>>;
    fn deserialize_tile(&self, bytes: &[u8]) -> Result<Box<dyn WalkTileHandle>>;
    fn assemble_tiles(
        &self,
        config: &Config,
        size: u32,
        origin: [i32; 3],
        initial: [i32; 3],
        water_y: f32,
        terrain: Option<&Terrain>,
        tiles: &[([i32; 3], Arc<tiles::Tile>)],
        exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
    ) -> Result<Box<dyn WalkMeshHandle>>;
    fn update_tiles(
        &self,
        prev: &Mesh,
        config: &Config,
        size: u32,
        origin: [i32; 3],
        initial: [i32; 3],
        water_y: f32,
        terrain: Option<&Terrain>,
        tiles: &[([i32; 3], Arc<tiles::Tile>)],
        exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
    ) -> Result<Box<dyn WalkMeshHandle>>;
}

static WALK_NAV_HOST: OnceLock<&'static dyn WalkNavHost> = OnceLock::new();

pub fn register_walk_nav_host(host: &'static dyn WalkNavHost) {
    let _ = WALK_NAV_HOST.set(host);
}

pub fn walk_nav_host() -> Option<&'static dyn WalkNavHost> {
    WALK_NAV_HOST.get().copied()
}

pub struct NavProbe<'a>(Box<dyn WalkNavProbeHandle<'a> + 'a>);

impl<'a> NavProbe<'a> {
    pub fn new(
        mesh: &'a Mesh,
        terrain: &'a Terrain,
        physics: &'a Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
    ) -> Result<Self> {
        mesh.0
            .new_probe(terrain, physics, profile, actor, from)
            .map(Self)
    }
    pub fn path_cost(&self, to: Point, budget: usize) -> Result<(Option<f32>, usize, bool)> {
        self.0.path_cost(to, budget)
    }
}

#[derive(Debug)]
pub struct Mesh(Box<dyn WalkMeshHandle>);

impl Mesh {
    pub fn from_handle(handle: Box<dyn WalkMeshHandle>) -> Self {
        Self(handle)
    }
    pub fn handle(&self) -> &dyn WalkMeshHandle {
        self.0.as_ref()
    }
    pub fn config(&self) -> &Config {
        self.0.config()
    }
    pub fn revision(&self) -> &str {
        self.0.revision()
    }
    pub fn from_project(p: &Project) -> Result<Option<Arc<Self>>> {
        Self::from_project_with_plugins(p, &crate::plugin::global_sim_registry())
    }
    pub fn from_project_with_plugins(
        p: &Project,
        plugins: &crate::plugin::PluginRegistry,
    ) -> Result<Option<Arc<Self>>> {
        if p.game
            .play
            .as_ref()
            .and_then(|v| v.navigation.as_ref())
            .is_none()
        {
            return Ok(None);
        }
        walk_nav_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .from_project_with_plugins(p, plugins)
    }
    pub fn bake(
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
    ) -> Result<Self> {
        Self::bake_with_water(config, terrain, water_y, physics, None)
    }
    pub fn bake_with_water(
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Self> {
        walk_nav_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .bake_with_water(config, terrain, water_y, physics, water)
            .map(Self)
    }
    pub fn snap(&self, profile: &str, point: Point, max_radius: f32) -> Result<Option<Point>> {
        self.0.snap(profile, point, max_radius)
    }
    pub fn route(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        request: &Request,
        limit: usize,
    ) -> Result<Value> {
        self.0.route(terrain, physics, request, limit)
    }
    pub fn route_in(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        request: &Request,
        limit: usize,
        frame: &Frame<'_>,
    ) -> Result<Value> {
        self.0.route_in(terrain, physics, request, limit, frame)
    }
    pub fn check(&self, terrain: &Terrain, physics: &Physics, check: &Check) -> Result<Value> {
        self.0.check(terrain, physics, check)
    }
    pub fn prove(
        &self,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        clock: u32,
        proof: &Proof,
    ) -> Result<Value> {
        self.0.prove(terrain, water_y, physics, clock, proof)
    }
    pub fn overlay(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        q: &Preview,
        mut line: impl FnMut(Mark, Point, Point),
    ) -> Result<Value> {
        self.0.overlay(terrain, physics, q, &mut line)
    }
    pub fn regions(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
        window: (usize, usize),
    ) -> Result<Value> {
        self.0.regions(terrain, physics, profile, actor, from, window)
    }
    pub fn page(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        table: &str,
        window: (usize, usize),
    ) -> Result<Value> {
        self.0.page(terrain, physics, profile, actor, table, window)
    }
    pub fn inspect(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        source: bool,
    ) -> Result<Value> {
        self.0.inspect(terrain, physics, profile, actor, source)
    }
}

#[derive(Debug)]
pub struct Agents(Option<Box<dyn WalkAgentsHandle>>);

impl Default for Agents {
    fn default() -> Self {
        Self(walk_nav_host().map(WalkNavHost::new_agents))
    }
}

impl Clone for Agents {
    fn clone(&self) -> Self {
        Self(self.0.as_ref().map(|h| h.clone_box()))
    }
}

impl PartialEq for Agents {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => a.eq_handle(b.as_ref()),
            _ => false,
        }
    }
}

impl Serialize for Agents {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match &self.0 {
            Some(handle) => {
                let typed = handle
                    .to_typed_json()
                    .map_err(serde::ser::Error::custom)?;
                typed.serialize(serializer)
            }
            None => TypedJson::Object(Vec::new()).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Agents {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let host = walk_nav_host().ok_or_else(|| serde::de::Error::custom(MISSING_HOST))?;
        host.deserialize_agents(value)
            .map(|h| Self(Some(h)))
            .map_err(serde::de::Error::custom)
    }
}

impl Agents {
    pub fn from_handle(handle: Box<dyn WalkAgentsHandle>) -> Self {
        Self(Some(handle))
    }
    pub fn handle(&self) -> Option<&(dyn WalkAgentsHandle + 'static)> {
        self.0.as_deref()
    }
    pub fn handle_mut(&mut self) -> Option<&mut (dyn WalkAgentsHandle + 'static)> {
        self.0.as_deref_mut()
    }
    fn inner(&self) -> Result<&(dyn WalkAgentsHandle + 'static)> {
        self.0.as_deref().ok_or_else(|| MISSING_HOST.to_string())
    }
    fn inner_mut(&mut self) -> Result<&mut (dyn WalkAgentsHandle + 'static)> {
        self.0.as_deref_mut().ok_or_else(|| MISSING_HOST.to_string())
    }
    pub fn shift(&mut self, delta: Point) {
        if let Some(h) = self.0.as_deref_mut() {
            h.shift(delta);
        }
    }
    pub fn forget(&mut self, id: &str) {
        if let Some(h) = self.0.as_deref_mut() {
            h.forget(id);
        }
    }
    pub fn report(&self, id: &str) -> Option<Value> {
        self.0.as_deref()?.report(id)
    }
    pub fn inspect(&self, id: &str) -> Option<Value> {
        self.0.as_deref()?.inspect(id)
    }
    pub fn details(
        &self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        id: &str,
    ) -> Result<Option<Value>> {
        self.inner()?.details(mesh, terrain, physics, id)
    }
    pub fn summary(&self) -> Value {
        self.0
            .as_deref()
            .map(WalkAgentsHandle::summary)
            .unwrap_or_else(|| json!({}))
    }
    pub fn mesh<'a>(&'a self, base: &'a Mesh) -> &'a Mesh {
        self.0.as_deref().map_or(base, |h| h.mesh(base))
    }
    pub fn query(
        &mut self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
    ) -> Result<Value> {
        self.query_with_water(mesh, terrain, physics, tick, query, &Frame::default(), None)
    }
    pub fn query_with_water(
        &mut self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
        frame: &Frame<'_>,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Value> {
        self.inner_mut()?
            .query_with_water(mesh, terrain, physics, tick, query, frame, water)
    }
    pub fn travel(
        &mut self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.travel_with_water(mesh, terrain, physics, tick, goals, &Frame::default(), None)
    }
    pub fn travel_with_water(
        &mut self,
        mesh: &Mesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
        frame: &Frame<'_>,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.inner_mut()?
            .travel_with_water(mesh, terrain, physics, tick, goals, frame, water)
    }
}

pub mod tiles {
    use super::*;

    #[derive(Debug)]
    pub struct Tile(Box<dyn WalkTileHandle>);

    impl Tile {
        pub fn from_handle(handle: Box<dyn WalkTileHandle>) -> Self {
            Self(handle)
        }
        pub fn handle(&self) -> &dyn WalkTileHandle {
            self.0.as_ref()
        }
        pub fn side(&self) -> u32 {
            self.0.side()
        }
        pub fn digest(&self) -> &str {
            self.0.digest()
        }
        pub fn spans(&self) -> usize {
            self.0.spans()
        }
        pub fn bytes(&self) -> usize {
            self.0.bytes()
        }
        pub fn seams(&self) -> usize {
            self.0.seams()
        }
        pub fn valid_cache(&self, config: &Config, size: u32) -> bool {
            self.0.valid_cache(config, size)
        }
        pub fn to_json_bytes(&self) -> Result<Vec<u8>> {
            self.0.to_json_bytes()
        }
        pub fn from_json_bytes(bytes: &[u8]) -> Result<Self> {
            walk_nav_host()
                .ok_or_else(|| MISSING_HOST.to_string())?
                .deserialize_tile(bytes)
                .map(Self)
        }
    }

    pub fn side(config: &Config, size: u32) -> Result<(u32, u32)> {
        let k = f64::from(size) / f64::from(config.cell);
        if k.fract().abs() > 1e-6 || !(4. ..=256.).contains(&k) {
            return Err(format!(
                "streamed navigation needs a cell size that divides {size} m into 4–256 columns"
            ));
        }
        let reach = config
            .profiles
            .values()
            .map(|p| p.radius + p.padding)
            .fold(0f32, f32::max);
        let margin = (reach / config.cell).ceil() as u32 + 2;
        // A tile sees the eight cells around it and nothing beyond them.
        if margin > k as u32 {
            return Err(format!(
                "streamed navigation needs cells of at least {:.0} m for a body {reach} m in radius; they are {size} m",
                margin as f32 * config.cell
            ));
        }
        Ok((k as u32, margin))
    }

    pub fn bake_in(
        config: &Config,
        size: u32,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        y_range: [f32; 2],
    ) -> Result<Tile> {
        walk_nav_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .bake_tile(config, size, terrain, water_y, physics, y_range)
            .map(Tile)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn assemble_in(
        config: &Config,
        size: u32,
        origin: [i32; 3],
        initial: [i32; 3],
        water_y: f32,
        terrain: Option<&Terrain>,
        tiles: &[([i32; 3], Arc<Tile>)],
        exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
    ) -> Result<Mesh> {
        walk_nav_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .assemble_tiles(
                config, size, origin, initial, water_y, terrain, tiles, exists,
            )
            .map(Mesh)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_in(
        prev: &Mesh,
        config: &Config,
        size: u32,
        origin: [i32; 3],
        initial: [i32; 3],
        water_y: f32,
        terrain: Option<&Terrain>,
        tiles: &[([i32; 3], Arc<Tile>)],
        exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
    ) -> Result<Mesh> {
        walk_nav_host()
            .ok_or_else(|| MISSING_HOST.to_string())?
            .update_tiles(
                prev, config, size, origin, initial, water_y, terrain, tiles, exists,
            )
            .map(Mesh)
    }
}

impl crate::Arcade {
    pub(crate) fn request_navigation(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        query: &Value,
    ) -> Result<Value> {
        let mesh = stage
            .walk
            .as_ref()
            .map_err(Clone::clone)?
            .as_ref()
            .ok_or("route queries need play.navigation")?;
        let native_water = stage.native_plugins.iter().find_map(|plugin| {
            let state = self.native_states.get_raw(plugin.id())?;
            plugin.water_field(state)
        });
        self.navigation
            .as_mut()
            .ok_or("navigation state unavailable")?
            .query_with_water(
                mesh,
                &stage.terrain,
                &self.physics,
                tick,
                query,
                &Frame::of(stage),
                native_water,
            )
    }
    pub(crate) fn navigate(
        &mut self,
        stage: &crate::Stage,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        let mesh = stage
            .walk
            .as_ref()
            .map_err(Clone::clone)?
            .as_ref()
            .ok_or("navigate needs play.navigation")?;
        let native_water = stage.native_plugins.iter().find_map(|plugin| {
            let state = self.native_states.get_raw(plugin.id())?;
            plugin.water_field(state)
        });
        self.navigation
            .as_mut()
            .ok_or("navigation state unavailable")?
            .travel_with_water(
                mesh,
                &stage.terrain,
                &self.physics,
                tick,
                goals,
                &Frame::of(stage),
                native_water,
            )
    }
    /// The level's walk mesh with any runtime rebake applied.
    pub fn walk_mesh<'a>(&'a self, stage: &'a crate::Stage) -> Option<&'a Mesh> {
        let base = stage.walk.as_ref().ok()?.as_deref()?;
        Some(self.navigation.as_ref().map_or(base, |a| a.mesh(base)))
    }
}
