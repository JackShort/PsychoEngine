//! Stable queries over authored entity origins, initial Body poses and shared
//! terrain. Action-time queries instead call the committed Physics snapshot.
use super::*;
use crate::{
    BodyKind, Entity, Landform, Navigation, Physics, Pos, Project,
    physics::{Hit, PhysicsQuery, Plane, QueryFilter},
};
use std::collections::BTreeMap;

fn all_bits() -> u32 {
    u32::MAX
}
fn default_limit() -> usize {
    64
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntityFilter {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub ignore: Option<String>,
    #[serde(default)]
    pub bodies_only: bool,
    #[serde(default)]
    pub sensors: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default = "all_bits")]
    pub mask: u32,
    #[serde(default = "all_bits")]
    pub layer: u32,
    #[serde(default = "default_limit")]
    pub limit: usize,
}
impl Default for EntityFilter {
    fn default() -> Self {
        Self {
            tags: vec![],
            ignore: None,
            bodies_only: false,
            sensors: false,
            disabled: false,
            layer: u32::MAX,
            mask: u32::MAX,
            limit: 64,
        }
    }
}
impl EntityFilter {
    fn matches(&self, e: &Entity) -> bool {
        if self.ignore.as_deref() == Some(e.id.as_str())
            || self.tags.iter().any(|t| !e.tags.contains(t))
        {
            return false;
        }
        if let Some(body) = &e.components.body {
            (self.disabled || body.enabled)
                && (self.sensors || !body.sensor)
                && self.mask & body.layer != 0
                && self.layer & body.mask != 0
        } else {
            !self.bodies_only
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SpatialQuery {
    Nearest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plane: Option<Plane>,
        origin: [f32; 3],
        #[serde(default)]
        max_distance: Option<f32>,
        #[serde(default)]
        filter: EntityFilter,
    },
    Region {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plane: Option<Plane>,
        #[serde(default)]
        bounds: Option<[f32; 6]>,
        #[serde(default)]
        regions: Vec<Region>,
        #[serde(default)]
        filter: EntityFilter,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Neighbor {
    pub id: String,
    pub position: [f32; 3],
    pub distance: Option<f64>,
    pub kind: Option<BodyKind>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Neighborhood {
    pub hits: Vec<Neighbor>,
    pub total: usize,
    pub truncated: bool,
    #[serde(default)]
    pub index: QueryStats,
}

pub struct AuthoredSpace<'a> {
    pub physics: Physics,
    project: &'a Project,
    terrain: &'a Terrain,
    level: f32,
    entities: Vec<&'a Entity>,
    index: PointIndex,
}
impl<'a> AuthoredSpace<'a> {
    pub fn new(p: &'a Project) -> Result<Self> {
        let terrain = p.game.terrain();
        terrain.validate()?;
        let config = p
            .game
            .play
            .as_ref()
            .map(|v| v.physics.clone())
            .unwrap_or_default();
        let mut physics = Physics::with_body_limit(config, p.budgets().world.bodies)?;
        let map = p
            .scene
            .entities
            .iter()
            .map(|e| (e.id.as_str(), e))
            .collect::<BTreeMap<_, _>>();
        let mut positions = Vec::with_capacity(map.len());
        for e in map.values() {
            let tr = &e.components.transform;
            let mut position = Vec3::from_array(tr.translation);
            let mut rotation = glam::Quat::from_array(tr.rotation).normalize();
            let mut current = *e;
            let mut depth = 0;
            while let Some(parent) = current.parent.as_deref() {
                depth += 1;
                if depth > map.len() {
                    return Err(format!("Parent cycle at {}", e.id));
                }
                current = map
                    .get(parent)
                    .ok_or_else(|| format!("No parent {parent}"))?;
                let t = &current.components.transform;
                let pq = glam::Quat::from_array(t.rotation).normalize();
                position = Vec3::from_array(t.translation)
                    + pq * (Vec3::from_array(t.scale) * position);
                rotation = (pq * rotation).normalize();
            }
            let [x, _, z] = current.components.transform.translation;
            position.y += terrain.height(x, z);
            if !position.is_finite() {
                return Err(format!("Invalid world position on {}", e.id));
            }
            if let Some(b) = &e.components.body {
                physics.insert(&e.id, b, position.to_array(), rotation.to_array())?;
            }
            positions.push(position.to_array());
        }
        if let Some(play)=&p.game.play{play.cell_solids.install(&mut physics)?;}
        physics.validate()?;
        let index = PointIndex::new(positions)?;
        Ok(Self {
            physics,
            project: p,
            terrain,
            index,
            entities: map.into_values().collect(),
            level: p.game.environment.water_y,
        })
    }
    pub fn cast(&self, query: &PhysicsQuery) -> Result<Vec<Hit>> {
        self.physics.query(self.terrain, query)
    }
    pub fn query(&self, query: &SpatialQuery) -> Result<Neighborhood> {
        // Origin searches normally include authored draw depth. The
        // caller can select a plane explicitly, including in a 3D project.
        // Results always retain the original world-space position.
        let plane = match query {
            SpatialQuery::Nearest { plane, .. } | SpatialQuery::Region { plane, .. } => *plane,
        };
        let project = |point| plane.map_or(point, |p| p.project(point));
        let second = if plane == Some(Plane::Xy) { 1 } else { 2 };
        let mut shapes = vec![];
        let (lo, hi, filter, nearest) = match query {
            SpatialQuery::Nearest {
                origin,
                max_distance,
                filter,
                ..
            } => {
                let r = max_distance.unwrap_or(100_000.);
                if !(0.0..=100_000.).contains(&r) || !origin.iter().all(|a| a.abs() <= 100_000.) {
                    return Err("Invalid nearest origin or distance".into());
                }
                let center = project(vector(*origin));
                (
                    center - DVec3::splat(f64::from(r)),
                    center + DVec3::splat(f64::from(r)),
                    filter,
                    Some((center, f64::from(r))),
                )
            }
            SpatialQuery::Region {
                bounds,
                regions,
                filter,
                ..
            } => {
                if bounds.is_none() && regions.is_empty() {
                    return Err("Region search needs bounds or polygon regions".into());
                }
                if regions.len() > 128 || regions.iter().map(Region::vertices).sum::<usize>() > 4096
                {
                    return Err("Too many search polygons or vertices".into());
                }
                let [x, y, z, u, v, w] = bounds.unwrap_or([
                    -100_000., -100_000., -100_000., 100_000., 100_000., 100_000.,
                ]);
                let (mut lo, mut hi) = (vector([x, y, z]), vector([u, v, w]));
                if !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all() {
                    return Err("Expected ordered XYZ bounds".into());
                }
                lo = project(lo);
                hi = project(hi);
                if !regions.is_empty() {
                    let mut min = DVec2::splat(f64::INFINITY);
                    let mut max = DVec2::splat(f64::NEG_INFINITY);
                    for polygon in regions {
                        let poly = polygon.normalized()?;
                        for &point in &poly.outer {
                            min = min.min(DVec2::from_array(point));
                            max = max.max(DVec2::from_array(point));
                        }
                        shapes.push(poly);
                    }
                    lo.x = lo.x.max(min.x);
                    lo[second] = lo[second].max(min.y);
                    hi.x = hi.x.min(max.x);
                    hi[second] = hi[second].min(max.y);
                }
                (lo, hi, filter, None)
            }
        };
        if !(1..=4096).contains(&filter.limit) || filter.tags.len() > 32 {
            return Err("Expected up to 32 required tags and limit 1–4096".into());
        }
        let (mut from, mut to) = (lo.to_array(), hi.to_array());
        if plane.is_some() {
            from[3 - second] = f64::NEG_INFINITY;
            to[3 - second] = f64::INFINITY;
        }
        let mut hits = vec![];
        let index = self.index.visit(from, to, |i, p| {
            let e = self.entities[i];
            if !filter.matches(e) {
                return;
            }
            let pos = project(vector(p));
            if !shapes.is_empty() && !shapes.iter().any(|s| s.contains([pos.x, pos[second]])) {
                return;
            }
            let distance = if let Some((origin, r)) = nearest {
                let d = origin.distance(pos);
                if d > r {
                    return;
                }
                Some(d)
            } else {
                None
            };
            hits.push(Neighbor {
                id: e.id.clone(),
                position: p,
                distance,
                kind: e.components.body.as_ref().map(|b| b.kind),
            });
        });
        hits.sort_by(|a, b| {
            a.distance
                .unwrap_or(0.)
                .total_cmp(&b.distance.unwrap_or(0.))
                .then(a.id.cmp(&b.id))
        });
        let total = hits.len();
        hits.truncate(filter.limit);
        Ok(Neighborhood {
            hits,
            total,
            index,
            truncated: total > filter.limit,
        })
    }
}

fn radius() -> f32 {
    0.38
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SampleRequest {
    pub points: Vec<[f32; 2]>,
    /// Wave phase only. Body poses always come from the authored scene.
    #[serde(default)]
    pub tick: u32,
    #[serde(default = "radius")]
    pub radius: f32,
    /// Optional upper bound for a vertical Body ray. The starting point is
    /// one millimetre above the terrain. None skips the body search.
    #[serde(default)]
    pub overhead: Option<f32>,
    #[serde(default)]
    pub filter: QueryFilter,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TerrainSample {
    pub at: [f32; 2],
    pub height: Option<f32>,
    pub normal: Option<[f32; 3]>,
    pub grade: Option<f32>,
    pub slope_degrees: Option<f32>,
    pub surface: Option<String>,
    pub sand: Option<f32>,
    pub path: Option<f32>,
    pub water_level: Option<f32>,
    pub water_depth: Option<f32>,
    pub terrain_clearance: Option<f32>,
    pub walkable: Option<bool>,
    pub overhead: Option<Hit>,
}
impl<'a> AuthoredSpace<'a> {
    pub fn sample(&self, nav: &Navigation, request: &SampleRequest) -> Result<Vec<TerrainSample>> {
        if !(1..=1536).contains(&request.points.len())
            || !(0.0..=5.).contains(&request.radius)
            || request
                .overhead
                .is_some_and(|v| !(0.001..=4096.).contains(&v))
            || request
                .points
                .iter()
                .flatten()
                .any(|v| !v.is_finite() || v.abs() > 4096.)
        {
            return Err("Use 1–1536 XZ points within ±4096 m, radius 0–5 m and optional overhead 0.001–4096 m".into());
        }
        let t = self.terrain;
        let water = crate::plugin::services::static_water_field(self.project, Some(&self.physics));
        let seconds = request.tick as f32 / 60.;
        let index = request.overhead.map(|_| self.physics.query_index());
        let mut result = Vec::with_capacity(request.points.len());
        for &[x, z] in &request.points {
            let p = Pos::metres(x, z);
            let probe_y = water.rest_height(x, z).unwrap_or(self.level);
            let water_level = water
                .sample(glam::vec3(x, probe_y, z), seconds)
                .filter(|v| !v.is_waterfall)
                .map(|v| v.height);
            let mut row = TerrainSample {
                at: [x, z],
                height: None,
                normal: None,
                grade: None,
                slope_degrees: None,
                surface: None,
                sand: None,
                path: None,
                water_level,
                water_depth: None,
                terrain_clearance: None,
                walkable: None,
                overhead: None,
            };
            if t.form != Landform::Void {
                let h = t.height(x, z);
                let n = t.normal(x, z);
                let slope = (n.x * n.x + n.z * n.z).sqrt();
                row.height = Some(h);
                row.normal = Some(n.to_array());
                row.grade = Some(slope / n.y);
                row.slope_degrees = Some(glam::Vec2::new(n.y, slope).to_angle().to_degrees());
                row.water_depth = Some(water_level.map_or(0., |w| (w - h).max(0.)));
                let path = t.road(x, z).min(4.);
                let sand = sand_fraction(&*water, x, z, h);
                row.surface = Some(
                    if path < 1. {
                        "trail"
                    } else if sand >= 0.5 {
                        "beach"
                    } else {
                        "turf"
                    }
                    .into(),
                );
                row.path = Some(path);
                row.sand = Some(sand);
                if p.inside() {
                    row.terrain_clearance =
                        nav.ground.as_ref().map(|g| g.distance(p) as f32 * 0.01);
                    row.walkable = Some(nav.valid(p, (request.radius * 100.).round() as i32));
                }
                if let (Some(distance), Some(index)) = (request.overhead, index.as_ref()) {
                    let filter = QueryFilter {
                        limit: 1,
                        terrain: false,
                        ..request.filter.clone()
                    };
                    row.overhead = index
                        .query(
                            t,
                            &PhysicsQuery::Ray {
                                origin: [x, h + 0.001, z],
                                direction: [0., 1., 0.],
                                distance,
                                filter,
                            },
                        )?
                        .into_iter()
                        .next();
                }
            }
            result.push(row)
        }
        Ok(result)
    }
}

/// Match the land material weight computed in art::landscape::tile, before
/// shader distance filtering and decorative albedo variation.
fn sand_fraction(water: &dyn crate::plugin::services::WaterField, x: f32, z: f32, height: f32) -> f32 {
    use crate::terrain::noise;
    let k = noise(x * 0.085, z * 0.085) * 0.4
        + noise(x * 0.31, z * 0.31) * 0.17
        + noise(x * 0.035, z * 0.035) * 0.38;
    water.sand_fraction(x, z, height, k)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_deep_hierarchy_is_placed_and_a_loop_refused() {
        for n in [40, 4096] {
            let mut p = crate::fixtures::example();
            p.game.terrain = Some(Terrain::default());
            p.scene.entities = (0..n)
                .map(|i| {
                    let mut e: Entity = serde_json::from_value(serde_json::json!({"id":format!("n{i}"),"name":"Link",
                        "components":{"Transform":{"translation":[0.25,0,0]}}}))
                    .unwrap();
                    e.parent = (i > 0).then(|| format!("n{}", i - 1));
                    e
                })
                .collect();
            let end = n as f64 * 0.25;
            let mut found = 0;
            AuthoredSpace::new(&p).unwrap().index.visit([end, -1e9, -1.], [end, 1e9, 1.], |_, _| found += 1);
            assert_eq!(found, 1);
            p.scene.entities[0].parent = Some(format!("n{}", n - 1));
            assert!(AuthoredSpace::new(&p).err().unwrap().contains("Parent cycle"));
        }
    }
}
