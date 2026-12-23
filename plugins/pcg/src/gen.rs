//! Metre-space geometry shared by procedural authors, cameras and paths.
//! Generation is deterministic. A request owns its inputs and no hidden
//! cursor, clock or renderer state participates in the result.

use glam::{DQuat, DVec2, DVec3, Vec3};
use serde::{Deserialize, Serialize};
use world::{Result, Terrain};

pub use world::geometry::{
    AuthoredSpace, EntityFilter, Neighbor, Neighborhood, Point, PointIndex, QueryStats, Region,
    Ring, SampleRequest, SpatialQuery, TerrainSample,
};

mod curve;
mod fit;
pub use fit::{CollisionFit, FitInfo, FitKind, FitSettings, FittedCollider, QueryCost, Residuals};
mod interior;
pub use interior::{
    FixtureSpec, FloorPlan, InteriorBlueprint, InteriorOutput, InteriorStats, OpeningSpec,
    RoomSpec, StairSpec, SurfaceStyle, WallSpec,
};
mod layers;
pub use layers::{
    Changes, Footprint, LayerAction, LayerCost, LayerEdit, LayerInput, LayerSpec, TerrainLayer,
    TerrainStack, intersects,
};
mod mesh;
pub use mesh::{Bounds, MAX_INDICES, MAX_VERTICES, Mesh, MeshInfo};
mod pcg;
pub use pcg::{
    MAX_PCG_NODES, MAX_PCG_POINTS, MAX_PCG_SPAWNS, PcgGraph, PcgNode, PcgNodeStats, PcgPoint,
    PcgResult, PcgSpawn, SampleMode,
};
mod polygon;
pub use polygon::{Join, Polygon, PolygonResult};
mod random;
pub use random::{Distribution, Draws, RandomRequest, RandomState, RandomStream};
mod scatter;
pub use scatter::{Placement, Rejections, Scatter, ScatterResult, SurfaceMode};
mod sweep;
pub use curve::{ArcTable, Curve, CurveKind, CurveSample, Sampling};
pub use sweep::{Junction, Repeat, Sweep, Swept};

fn vector(a: [f32; 3]) -> DVec3 {
    Vec3::from_array(a).as_dvec3()
}
fn xyz(v: DVec3) -> [f32; 3] {
    v.as_vec3().to_array().map(canonical)
}
fn canonical(v: f32) -> f32 {
    if v == 0. { 0. } else { v }
}
fn spin(axis: DVec3, angle: f64) -> DQuat {
    DQuat::from_scaled_axis(axis * angle)
}
fn checked_point(p: [f32; 3]) -> bool {
    p.into_iter().all(|x| x.abs() <= 4096.)
}
fn y_up() -> [f32; 3] {
    [0., 1., 0.]
}

#[cfg(test)]
mod tests;
