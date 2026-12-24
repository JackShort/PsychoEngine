//! Agent-specific walkable surfaces for scripted three-dimensional worlds.
//! The immutable bake joins stacked floor spans into coplanar polygons.
//! Navigation refines individual portals at runtime against moving bodies.
//! A route is always a proposal. Locomotion uses the physical controller.
use glam::{Vec2, Vec3, vec2, vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use world::navigation::walk::{
    Mesh as WorldMesh, WalkAgentsHandle, WalkMeshHandle, WalkNavHost, WalkNavProbeHandle,
    WalkTileHandle, tiles::Tile as WorldTile,
};
use world::physics::{CharacterMove, GROUND_ID, Hit, PhysicsQuery, QueryFilter, QueryIndex};
use world::plugin::{PluginRegistry, services::WaterField};
use world::typed_json::{TypedJson, to_typed_json};
use world::{BodyKind, Landform, Lent, Physics, Project, Result, Shape, Shared, Terrain, Water, valid_id};

pub use world::navigation::walk::{
    Action, Avoidance, Cell, Check, Config, Frame, Goal, Kind, Link, MAX_EXPANSIONS, Mark, Medium,
    Point, Preview, Profile, Proof, Request, Ride, Ticket, Traversal, Volume,
};

mod avoid;
mod bake;
mod cross;
mod drive;
mod graph;
mod hop;
mod live;
mod overlay;
mod proof;
mod rebake;
mod regions;
mod search;
pub mod tiles;
mod volume;
#[cfg(test)]
mod tests;

pub use bake::Mesh;
pub use drive::Agents;

use cross::FrameExt;
use graph::LinkExt;
use hop::{KindExt, TraversalExt};
use search::{RequestExt, TicketExt};
use volume::VolumeProfileExt;

const MAX_CELLS: usize = usize::MAX / 2;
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
    p.iter().all(|x| x.is_finite() && x.abs() <= 100_000.)
}

pub(super) trait ProfileExt {
    fn filter(&self, ignore: Option<&str>) -> QueryFilter;
    fn floor_normal(&self) -> f32;
    fn shape(&self) -> (Shape, f32);
    fn crown(&self, by: f32) -> (Shape, f32);
    fn check_actor(&self, physics: &Physics, id: &str) -> Result<Point>;
}

impl ProfileExt for Profile {
    fn filter(&self, ignore: Option<&str>) -> QueryFilter {
        QueryFilter {
            terrain: false,
            sensors: false,
            ignore: ignore.map(str::to_string),
            limit: 1,
            layer: self.layer,
            mask: self.mask,
            hit_regions: false,
            subtick: None,
        }
    }
    fn floor_normal(&self) -> f32 {
        Vec2::from_angle(self.max_slope_degrees.to_radians()).x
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
    /// The same body with its crown higher or lower, and the same underside.
    fn crown(&self, by: f32) -> (Shape, f32) {
        let (Shape::Capsule { radius, half_height }, lift) = self.shape() else {
            unreachable!()
        };
        let by = (by * 0.5).max(-half_height);
        (Shape::Capsule { radius, half_height: half_height + by }, lift + by)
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

// ============================================================================
// WalkNavHost Seam Implementation
// ============================================================================

#[derive(Clone, Debug)]
pub(super) struct MeshHandle(pub(super) Arc<Mesh>);

#[derive(Clone, Debug)]
pub(super) struct TileHandle(pub(super) Arc<tiles::Tile>);

pub(super) fn unwrap_mesh(mesh: &WorldMesh) -> Result<&Mesh> {
    mesh.handle()
        .as_any()
        .downcast_ref::<MeshHandle>()
        .map(|h| h.0.as_ref())
        .ok_or_else(|| "walk mesh handle belongs to another navigation host".to_string())
}

pub(super) fn unwrap_tile(tile: &WorldTile) -> Result<&Arc<tiles::Tile>> {
    tile.handle()
        .as_any()
        .downcast_ref::<TileHandle>()
        .map(|h| &h.0)
        .ok_or_else(|| "walk tile handle belongs to another navigation host".to_string())
}

impl<'a> WalkNavProbeHandle<'a> for search::NavProbe<'a> {
    fn path_cost(&self, to: Point, budget: usize) -> Result<(Option<f32>, usize, bool)> {
        search::NavProbe::path_cost(self, to, budget)
    }
}

impl WalkMeshHandle for MeshHandle {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn config(&self) -> &Config {
        &self.0.config
    }
    fn revision(&self) -> &str {
        &self.0.revision
    }
    fn snap(&self, profile: &str, point: Point, max_radius: f32) -> Result<Option<Point>> {
        self.0.snap(profile, point, max_radius)
    }
    fn new_probe<'a>(
        &'a self,
        terrain: &'a Terrain,
        physics: &'a Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
    ) -> Result<Box<dyn WalkNavProbeHandle<'a> + 'a>> {
        let probe = search::NavProbe::new(&self.0, terrain, physics, profile, actor, from)?;
        Ok(Box::new(probe))
    }
    fn route(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        request: &Request,
        limit: usize,
    ) -> Result<Value> {
        self.0.route(terrain, physics, request, limit)
    }
    fn route_in(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        request: &Request,
        limit: usize,
        frame: &Frame<'_>,
    ) -> Result<Value> {
        self.0.route_in(terrain, physics, request, limit, frame)
    }
    fn check(&self, terrain: &Terrain, physics: &Physics, check: &Check) -> Result<Value> {
        self.0.check(terrain, physics, check)
    }
    fn prove(
        &self,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        clock: u32,
        proof: &Proof,
    ) -> Result<Value> {
        self.0.prove(terrain, water_y, physics, clock, proof)
    }
    fn overlay(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        q: &Preview,
        line: &mut dyn FnMut(Mark, Point, Point),
    ) -> Result<Value> {
        self.0.overlay(terrain, physics, q, line)
    }
    fn regions(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
        window: (usize, usize),
    ) -> Result<Value> {
        self.0
            .regions(terrain, physics, profile, actor, from, window)
    }
    fn page(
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
    fn inspect(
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

impl WalkAgentsHandle for Agents {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn WalkAgentsHandle> {
        Box::new(self.clone())
    }
    fn eq_handle(&self, other: &dyn WalkAgentsHandle) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|o| o == self)
    }
    fn to_typed_json(&self) -> Result<TypedJson> {
        to_typed_json(self)
    }
    fn report(&self, id: &str) -> Option<Value> {
        Agents::report(self, id)
    }
    fn inspect(&self, id: &str) -> Option<Value> {
        Agents::inspect(self, id)
    }
    fn details(
        &self,
        mesh: &WorldMesh,
        terrain: &Terrain,
        physics: &Physics,
        id: &str,
    ) -> Result<Option<Value>> {
        Agents::details(self, unwrap_mesh(mesh)?, terrain, physics, id)
    }
    fn summary(&self) -> Value {
        Agents::summary(self)
    }
    fn mesh<'a>(&'a self, base: &'a WorldMesh) -> &'a WorldMesh {
        self.world_mesh(base)
    }
    fn shift(&mut self, delta: Point) {
        Agents::shift(self, delta);
    }
    fn forget(&mut self, id: &str) {
        Agents::forget(self, id);
    }
    fn query_with_water(
        &mut self,
        mesh: &WorldMesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
        frame: &Frame<'_>,
        water: Option<&dyn WaterField>,
    ) -> Result<Value> {
        Agents::query_with_water(
            self,
            unwrap_mesh(mesh)?,
            terrain,
            physics,
            tick,
            query,
            frame,
            water,
        )
    }
    fn travel_with_water(
        &mut self,
        mesh: &WorldMesh,
        terrain: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
        frame: &Frame<'_>,
        water: Option<&dyn WaterField>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        Agents::travel_with_water(
            self,
            unwrap_mesh(mesh)?,
            terrain,
            physics,
            tick,
            goals,
            frame,
            water,
        )
    }
}

impl WalkTileHandle for TileHandle {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn side(&self) -> u32 {
        self.0.side
    }
    fn digest(&self) -> &str {
        &self.0.digest
    }
    fn spans(&self) -> usize {
        self.0.spans()
    }
    fn bytes(&self) -> usize {
        self.0.bytes()
    }
    fn seams(&self) -> usize {
        self.0.seams()
    }
    fn valid_cache(&self, config: &Config, size: u32) -> bool {
        self.0.valid_cache(config, size)
    }
    fn to_json_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(self.0.as_ref()).map_err(|e| e.to_string())
    }
}

/// Static `WalkNavHost` implementation registered by `pe_navigation::register_sim()`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Host;

pub static HOST: Host = Host;

impl WalkNavHost for Host {
    fn bake_with_water(
        &self,
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        water: Option<&dyn WaterField>,
    ) -> Result<Box<dyn WalkMeshHandle>> {
        let mesh = Mesh::bake_with_water(config, terrain, water_y, physics, water)?;
        Ok(Box::new(MeshHandle(Arc::new(mesh))))
    }
    fn from_project_with_plugins(
        &self,
        p: &Project,
        plugins: &PluginRegistry,
    ) -> Result<Option<Arc<WorldMesh>>> {
        Ok(Mesh::from_project_with_plugins(p, plugins)?
            .map(|arc| Arc::new(WorldMesh::from_handle(Box::new(MeshHandle(arc))))))
    }
    fn new_agents(&self) -> Box<dyn WalkAgentsHandle> {
        Box::new(Agents::default())
    }
    fn deserialize_agents(&self, value: Value) -> Result<Box<dyn WalkAgentsHandle>> {
        let agents: Agents = serde_json::from_value(value).map_err(|e| e.to_string())?;
        Ok(Box::new(agents))
    }
    fn bake_tile(
        &self,
        config: &Config,
        size: u32,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        y_range: [f32; 2],
    ) -> Result<Box<dyn WalkTileHandle>> {
        let tile = tiles::bake_in(config, size, terrain, water_y, physics, y_range)?;
        Ok(Box::new(TileHandle(Arc::new(tile))))
    }
    fn deserialize_tile(&self, bytes: &[u8]) -> Result<Box<dyn WalkTileHandle>> {
        let tile: tiles::Tile = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        Ok(Box::new(TileHandle(Arc::new(tile))))
    }
    fn assemble_tiles(
        &self,
        config: &Config,
        size: u32,
        origin: [i32; 3],
        initial: [i32; 3],
        water_y: f32,
        terrain: Option<&Terrain>,
        tiles: &[([i32; 3], Arc<WorldTile>)],
        exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
    ) -> Result<Box<dyn WalkMeshHandle>> {
        let concrete: Vec<([i32; 3], Arc<tiles::Tile>)> = tiles
            .iter()
            .map(|(c, t)| Ok((*c, unwrap_tile(t)?.clone())))
            .collect::<Result<_>>()?;
        let mesh = tiles::assemble_in(
            config, size, origin, initial, water_y, terrain, &concrete, exists,
        )?;
        Ok(Box::new(MeshHandle(Arc::new(mesh))))
    }
    fn update_tiles(
        &self,
        prev: &WorldMesh,
        config: &Config,
        size: u32,
        origin: [i32; 3],
        initial: [i32; 3],
        water_y: f32,
        terrain: Option<&Terrain>,
        tiles: &[([i32; 3], Arc<WorldTile>)],
        exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
    ) -> Result<Box<dyn WalkMeshHandle>> {
        let prev_mesh = unwrap_mesh(prev)?;
        let concrete: Vec<([i32; 3], Arc<tiles::Tile>)> = tiles
            .iter()
            .map(|(c, t)| Ok((*c, unwrap_tile(t)?.clone())))
            .collect::<Result<_>>()?;
        let mesh = tiles::update_in(
            prev_mesh, config, size, origin, initial, water_y, terrain, &concrete, exists,
        )?;
        Ok(Box::new(MeshHandle(Arc::new(mesh))))
    }
}
