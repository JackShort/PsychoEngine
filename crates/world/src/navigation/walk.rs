//! Agent-specific walkable surfaces for scripted three-dimensional worlds.
//! The immutable bake joins stacked floor spans into coplanar polygons.
//! Navigation refines individual portals at runtime against moving bodies.
//! A route is always a proposal. Locomotion uses the physical controller.
use crate::physics::{CharacterMove, GROUND_ID, Hit, PhysicsQuery, QueryFilter, QueryIndex};
use crate::{BodyKind, Landform, Physics, Project, Result, Shape, Terrain, Water, valid_id};
use glam::{Vec2, Vec3, vec2, vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod avoid;
mod bake;
mod cross;
mod drive;
mod graph;
mod hop;
pub(crate) mod guest;
mod live;
mod overlay;
pub use overlay::{Mark, Preview};
#[cfg(any(test, feature = "compiler"))]
mod proof;
mod rebake;
#[cfg(any(test, feature = "compiler"))]
mod regions;
mod search;
pub mod tiles;
mod volume;
#[cfg(any(test, feature = "compiler"))]
pub use proof::{Action, Proof};
#[cfg(test)]
mod tests;
pub use avoid::Avoidance;
pub use cross::Frame;
pub use hop::Traversal;
pub use volume::{Medium, Volume};
pub use bake::Mesh;
pub use drive::{Agents, Goal};
pub(crate) use search::NavProbe;
pub use search::{Check, Request, Ticket};

type Point = [f32; 3];
type Cell = u32;
pub const MAX_EXPANSIONS: usize = usize::MAX / 2;
const MAX_CELLS: usize = usize::MAX / 2;
const MAX_PROFILES: usize = usize::MAX;
const MAX_LINKS: usize = usize::MAX;
const MAX_ROUTE: usize = usize::MAX / 2;
const MAX_SEARCH: usize = usize::MAX / 2;
/// Why a search with a limit ended without an answer.
const EXHAUSTED: &str = "expansionLimit";
const MAX_FOLLOWERS: usize = usize::MAX;
const UNIT: [f32; 4] = [0., 0., 0., 1.];

fn horizontal(p: Point) -> Vec2 {
    vec2(p[0], p[2])
}
fn dist(a: Point, b: Point) -> f32 {
    (horizontal(a) - horizontal(b)).length()
}
fn finite(p: Point) -> bool {
    p.iter().all(|x| x.abs() <= 10000.)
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    /// [minX,minZ,maxX,maxZ], metres. The grid fills these exact bounds.
    pub bounds: [f32; 4],
    #[serde(default = "cell")]
    pub cell: f32,
    #[serde(default = "profiles")]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub links: Vec<Link>,
    /// Additional static bodies that may move or toggle during play.
    #[serde(default)]
    pub blockers: Vec<String>,
    #[serde(default = "budget")]
    pub expansions_per_tick: usize,
    /// Steering between followers and around other round moving bodies.
    #[serde(default, skip_serializing_if = "Avoidance::is_default")]
    pub avoidance: Avoidance,
    /// Grid columns rebuilt per tick after a baked body moves or is
    /// disabled. Zero refuses such a change, as a full bake would.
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
    /// Minimum width of supported footing around a point on a static body.
    /// Defaults to half the body radius. Zero allows balancing on a rail.
    pub support_radius: Option<f32>,
    pub wade_depth: Option<f32>,
    pub terrain: bool,
    pub layer: u32,
    pub mask: u32,
    /// Jumps, drops and climbs this agent can make, and which are generated.
    #[serde(skip_serializing_if = "Traversal::is_default")]
    pub traversal: Traversal,
    /// Walk on floors, or move through a volume of air or water.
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
        if !(0.025..=5.).contains(&self.radius)
            || !(2. * self.radius..=12.).contains(&self.height)
            || !(0.0..=2.).contains(&self.step_height)
            || !(0.0..=80.).contains(&self.max_slope_degrees)
            || !(0.0..=0.5).contains(&self.padding)
            || self
                .support_radius
                .is_some_and(|n| !(0.0..=self.radius).contains(&n))
            || self.layer == 0
            || self.wade_depth.is_some_and(|n| !(0.0..=100.).contains(&n))
        {
            return Err("expected radius 0.025–5 m, height ≥ diameter through 12 m, stepHeight 0–2 m, maxSlopeDegrees 0–80, padding 0–0.5 m, supportRadius 0 through radius, wadeDepth 0–100 m and a nonzero layer".into());
        }
        if !self.medium.is_walk() {
            self.volume.validate()?;
        }
        self.traversal.validate()
    }
    fn filter(&self, ignore: Option<&str>) -> QueryFilter {
        QueryFilter {
            terrain: false,
            sensors: false,
            ignore: ignore.map(str::to_string),
            limit: 1,
            layer: self.layer,
            mask: self.mask,
            hit_regions: false,
        }
    }
    fn floor_normal(&self) -> f32 {
        Vec2::from_angle(self.max_slope_degrees.to_radians()).x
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
    /// Reserve the torso and crown above the step band. A short riser is
    /// tested against the step limit at every portal, not treated as a wall.
    fn shape(&self) -> (Shape, f32) {
        let radius = self.radius + self.padding;
        // A body in a volume has no feet to lift over a step.
        let step = if self.medium.is_walk() {
            self.step_height.min((self.height - 2. * radius).max(0.))
        } else {
            0.
        };
        let half_height = ((self.height + self.padding - step) * 0.5 - radius).max(0.);
        (
            Shape::Capsule {
                radius,
                half_height,
            },
            step + radius + half_height + 0.003,
        )
    }
    fn check_actor(&self, physics: &Physics, id: &str) -> Result<Point> {
        let b = physics
            .body(id)
            .ok_or_else(|| format!("unknown navigation actor {id}"))?;
        let p = physics.pose(id).unwrap();
        if b.kind != BodyKind::Kinematic || b.sensor || !p.enabled {
            return Err(format!(
                "{id}: navigation requires an enabled solid kinematic body"
            ));
        }
        let (radius, height) = match &b.shape {
            Shape::Capsule {
                radius,
                half_height,
            } => (*radius, 2. * (radius + half_height)),
            Shape::Sphere { radius } => (*radius, 2. * radius),
            _ => {
                return Err(format!(
                    "{id}: use an upright capsule or sphere for navigation"
                ));
            }
        };
        if (radius - self.radius).abs() > 0.0001
            || (height - self.height).abs() > 0.0001
            || b.layer != self.layer
            || b.mask != self.mask
            || b.terrain != self.terrain
            || (height > 2. * radius && (p.rotation[0].abs() + p.rotation[2].abs() > 0.0001))
        {
            return Err(format!(
                "{id}: navigation profile must match Body height, radius, layer, mask, terrain and upright orientation"
            ));
        }
        let mut at = p.translation;
        at[1] -= height * 0.5;
        Ok(at)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Passage,
    Door,
    Platform,
    /// A ballistic arc between two landings.
    Jump,
    /// Off an edge and down under gravity. One way.
    Drop,
    /// Up or down a face between two landings.
    Climb,
    /// A climb along an authored ladder.
    Ladder,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ride {
    /// Deck positions in world space at the two landings. A platform without
    /// a ride is a moving bridge which must span both landings simultaneously.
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
        // A volume sizes its own lattice, so check it before counting cells.
        for (name, profile) in &self.profiles {
            if !valid_id(name) {
                return Err(format!("invalid navigation profile {name}"));
            }
            profile.validate().map_err(|e| format!("{name}: {e}"))?;
        }
        let grid = bake::Grid::new(self);
        let _ = (MAX_PROFILES, MAX_LINKS);
        let mut ids = BTreeSet::new();
        for l in &self.links {
            if !valid_id(&l.id)
                || !ids.insert(&l.id)
                || !finite(l.from)
                || !finite(l.to)
                || grid.column(l.from).is_none()
                || grid.column(l.to).is_none()
                || (Vec3::from(l.from) - Vec3::from(l.to)).length() < 0.05
                || !(0.05..=30.).contains(&l.width)
                || !(0.0..=1000.).contains(&l.extra_cost)
                || matches!(l.kind, Kind::Door | Kind::Platform) != l.body.is_some()
                || l.kind == Kind::Drop && l.bidirectional
                || l.body.as_ref().is_some_and(|id| !valid_id(id))
                || l.ride.as_ref().is_some_and(|r| {
                    l.kind != Kind::Platform
                        || !finite(r.board)
                        || !finite(r.exit)
                        || !(0.01..=1.).contains(&r.tolerance)
                        || dist(r.board, l.from) > 5.
                        || dist(r.exit, l.to) > 5.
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
