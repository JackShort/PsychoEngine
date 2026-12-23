//! Bounded deterministic placement. A slot owns its own random branch, so
//! adding constraints never changes the candidates of an unrelated slot.
use super::*;
use world::{
    Landform, Physics, Shape, Transform,
    physics::{PhysicsQuery, QueryFilter},
};
use std::collections::BTreeMap;

fn scales() -> [f32; 2] {
    [1., 1.]
}
fn yaws() -> [f32; 2] {
    [0., 360.]
}
fn attempts() -> u8 {
    10
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scatter {
    pub state: RandomState,
    pub bounds: Footprint,
    pub count: usize,
    #[serde(default)]
    pub regions: Vec<Region>,
    #[serde(default)]
    pub spacing: f32,
    #[serde(default = "attempts")]
    pub attempts: u8,
    #[serde(default = "scales")]
    pub scale: [f32; 2],
    #[serde(default = "yaws")]
    pub yaw_degrees: [f32; 2],
    #[serde(default)]
    pub offset: f32,
    #[serde(default)]
    pub align_normal: bool,
    #[serde(default)]
    pub max_slope_degrees: Option<f32>,
    #[serde(default)]
    pub max_water_depth: Option<f32>,
    #[serde(default)]
    pub height_range: Option<[f32; 2]>,
    #[serde(default)]
    pub clear_paths: bool,
    /// Body-only spherical clearance in metres. Terrain is already sampled.
    #[serde(default)]
    pub clearance: Option<f32>,
    #[serde(default)]
    pub filter: QueryFilter,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Placement {
    pub slot: u32,
    pub transform: Transform,
    pub variation: u32,
}
fn is_zero(n: &u32) -> bool {
    *n == 0
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Rejections {
    pub region: u32,
    /// Candidates over a hole of a landscape, where nothing can stand.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hole: u32,
    pub spacing: u32,
    pub height: u32,
    pub slope: u32,
    pub water: u32,
    pub path: u32,
    pub body: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScatterResult {
    pub placements: Vec<Placement>,
    pub requested: usize,
    pub attempts: u32,
    pub rejected: Rejections,
    pub next: RandomState,
}
impl Scatter {
    pub fn build(
        &self,
        t: &Terrain,
        water: f32,
        physics: Option<&Physics>,
    ) -> Result<ScatterResult> {
        self.build_with_water(t, water, physics, None)
    }
    pub fn build_with_water(
        &self,
        t: &Terrain,
        water: f32,
        physics: Option<&Physics>,
        water_field: Option<&dyn world::plugin::services::WaterField>,
    ) -> Result<ScatterResult> {
        t.validate()?;
        let [x0, z0, x1, z1] = self.bounds;
        let ordered = |r: [f32; 2], lo: f32, hi: f32| lo <= r[0] && r[0] <= r[1] && r[1] <= hi;
        if !self.bounds.iter().all(|v| v.abs() <= 2000.)
            || !(x0 < x1 && z0 < z1)
            || !(1..=8192).contains(&self.count)
            || !(1..=32).contains(&self.attempts)
            || !ordered(self.scale, 0.001, 200.)
            || !ordered(self.yaw_degrees, -36000., 36000.)
            || !(0.0..=1024.).contains(&self.spacing)
            || (self.spacing > 0. && self.spacing < 0.001)
            || !self.offset.is_finite()
            || self.offset.abs() > 1024.
            || !water.is_finite()
            || self
                .max_slope_degrees
                .is_some_and(|x| !(0.0..=90.).contains(&x))
            || self
                .max_water_depth
                .is_some_and(|x| !(0.0..=4096.).contains(&x))
            || self
                .height_range
                .is_some_and(|r| !ordered(r, -4096., 4096.))
            || self.clearance.is_some_and(|r| !(0.001..=100.).contains(&r))
        {
            return Err("Expected ordered XZ bounds within ±2000 m, 1–8192 slots, attempts 1–32, nonnegative spacing, ordered scale and yaw ranges, and finite constraints".into());
        }
        if self.regions.len() > 128
            || self.regions.iter().map(Region::vertices).sum::<usize>() > 4096
        {
            return Err("Scatter mask exceeds 128 regions or 4096 points".into());
        }
        if self.regions.len() > 256
            || self.regions.iter().map(Region::vertices).sum::<usize>() > 4096
        {
            return Err("Scatter masks support 256 regions and 4096 vertices in total".into());
        }
        let masks = self
            .regions
            .iter()
            .map(Region::normalized)
            .collect::<Result<Vec<_>>>()?;
        let mut next = self.state.clone();
        next.cursor = next
            .cursor
            .checked_add(self.count as u32)
            .ok_or("Scatter stream exhausted")?;
        let root = RandomStream::new(self.state.clone())?;
        let mut result = ScatterResult {
            placements: vec![],
            requested: self.count,
            attempts: 0,
            rejected: Rejections::default(),
            next,
        };
        let fallback = world::plugin::services::TerrainWaterRef {
            terrain: t,
            water_y: water,
        };
        let water: &dyn world::plugin::services::WaterField = water_field.unwrap_or(&fallback);
        let spacing = f64::from(self.spacing);
        let mut cells: BTreeMap<(i32, i32), Vec<DVec2>> = BTreeMap::new();
        let floor_y = self
            .max_slope_degrees
            .map(|v| DVec2::from_angle(f64::from(v).to_radians()).x);
        let blockers = if self.clearance.is_some() {
            Some(
                physics
                    .ok_or("A scene is required for Body clearance")?
                    .query_index(),
            )
        } else {
            None
        };
        let range = |r: [f32; 2], u: f64| f64::from(r[0]) + (f64::from(r[1]) - f64::from(r[0])) * u;
        for index in 0..self.count as u32 {
            let slot = self.state.cursor + index;
            let mut stream = root.fork(slot);
            let scale = range(self.scale, stream.unit()?) as f32;
            let yaw = range(self.yaw_degrees, stream.unit()?).to_radians();
            let variation = stream.integer(i32::MIN, i32::MAX)? as u32;
            for _ in 0..self.attempts {
                result.attempts += 1;
                let x = range([x0, x1], stream.unit()?) as f32;
                let z = range([z0, z1], stream.unit()?) as f32;
                let point = DVec2::new(f64::from(x), f64::from(z));
                if !masks.is_empty() && !masks.iter().any(|poly| poly.contains(point.to_array())) {
                    result.rejected.region += 1;
                    continue;
                }
                if t.hole(x, z) {
                    result.rejected.hole += 1;
                    continue;
                }
                let cell = if spacing > 0. {
                    let [i, j] = (point / spacing).floor().to_array().map(|v| v as i32);
                    let close = (i - 1..=i + 1).any(|a| {
                        (j - 1..=j + 1).any(|b| {
                            cells.get(&(a, b)).is_some_and(|v| {
                                v.iter()
                                    .any(|&p| p.distance_squared(point) < spacing * spacing)
                            })
                        })
                    });
                    if close {
                        result.rejected.spacing += 1;
                        continue;
                    }
                    Some((i, j))
                } else {
                    None
                };
                let height = if t.form == Landform::Void {
                    0.
                } else {
                    t.height(x, z)
                };
                if self
                    .height_range
                    .is_some_and(|[lo, hi]| height < lo || height > hi)
                {
                    result.rejected.height += 1;
                    continue;
                }
                if self.clear_paths && t.road(x, z) < 1. {
                    result.rejected.path += 1;
                    continue;
                }
                if self.max_water_depth.is_some_and(|limit| {
                    water.rest_height(x, z).is_some_and(|h| h - height > limit)
                }) {
                    result.rejected.water += 1;
                    continue;
                }
                let normal = if (self.align_normal || floor_y.is_some()) && t.form != Landform::Void
                {
                    t.normal(x, z).as_dvec3().normalize()
                } else {
                    DVec3::Y
                };
                if floor_y.is_some_and(|grade| normal.y + 1e-7 < grade) {
                    result.rejected.slope += 1;
                    continue;
                }
                let translation = [x, height + self.offset, z];
                if let (Some(r), Some(scene)) = (self.clearance, blockers.as_ref()) {
                    let overlap = PhysicsQuery::Overlap {
                        shape: Shape::Sphere { radius: r },
                        translation: [x, translation[1] + r + 0.001, z],
                        rotation: [0., 0., 0., 1.],
                        filter: QueryFilter {
                            limit: 1,
                            terrain: false,
                            ..self.filter.clone()
                        },
                    };
                    if !scene.query(t, &overlap)?.is_empty() {
                        result.rejected.body += 1;
                        continue;
                    }
                }
                if let Some(cell) = cell {
                    cells.entry(cell).or_default().push(point)
                }
                let up = if self.align_normal {
                    DQuat::from_rotation_arc(DVec3::Y, normal)
                } else {
                    DQuat::IDENTITY
                };
                let q = (up * spin(DVec3::Y, yaw)).normalize();
                let transform = Transform {
                    translation,
                    rotation: q.to_array().map(|x| canonical(x as f32)),
                    scale: [scale; 3],
                };
                result.placements.push(Placement {
                    slot,
                    transform,
                    variation,
                });
                break;
            }
        }
        Ok(result)
    }
}
