//! Bounded deterministic placement. A slot owns its own random branch, so
//! adding constraints never changes the candidates of an unrelated slot.
use super::*;
use std::collections::BTreeMap;
use world::{
    Landform, Physics, Project, Shape, Transform,
    physics::{PhysicsQuery, QueryFilter},
    terrain_surface::{self, TerrainSurfaceSample},
};

fn scales() -> [f32; 2] {
    [1., 1.]
}
fn yaws() -> [f32; 2] {
    [0., 360.]
}
fn attempts() -> u8 {
    10
}

/// Which vertical 3D surface hits at `(x, z)` are eligible when sampling an
/// authored 3D mesh terrain via [`world::terrain_surface`].
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceMode {
    /// Highest 3D surface hit at `(x, z)` (default).
    #[default]
    Top,
    /// All 3D surface hits at `(x, z)` (cave floors, arch tops, overhangs, ledges, ceilings).
    All,
    /// Upward-facing floor hits inside caves or beneath ceilings/arches.
    CaveFloor,
    /// Downward-facing ceiling / soffit hits (`normal.y < -0.25`) for stalactites and hanging props.
    Ceiling,
}

impl SurfaceMode {
    pub fn is_top(&self) -> bool {
        *self == Self::Top
    }
}

/// Borrowed view of the optional 3D mesh terrain mask/material/region/road filters
/// shared by [`Scatter`] and [`PcgNode::Filter`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SurfaceMaskFilter<'a> {
    pub min_flow: Option<f32>,
    pub max_flow: Option<f32>,
    pub min_wear: Option<f32>,
    pub max_wear: Option<f32>,
    pub min_sediment: Option<f32>,
    pub min_talus: Option<f32>,
    pub min_wetness: Option<f32>,
    pub max_wetness: Option<f32>,
    pub cave_interior: Option<bool>,
    pub overhang: Option<bool>,
    pub terrain_material: Option<&'a str>,
    pub terrain_region: Option<&'a str>,
    pub avoid_roads: Option<bool>,
    pub clear_paths: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SurfaceMaskReject {
    Path,
    Mask,
    Material,
    TerrainRegion,
}

impl<'a> SurfaceMaskFilter<'a> {
    pub(crate) fn validate(&self) -> Result<()> {
        let check_unit = |v: Option<f32>, label: &str| -> Result<()> {
            if let Some(x) = v
                && !(0.0..=1.0).contains(&x)
            {
                return Err(format!("{label} must be a finite value in [0, 1]"));
            }
            Ok(())
        };
        let check_pair = |lo: Option<f32>, hi: Option<f32>, label: &str| -> Result<()> {
            if let (Some(a), Some(b)) = (lo, hi)
                && a > b
            {
                return Err(format!("{label} minimum must not exceed maximum"));
            }
            Ok(())
        };
        check_unit(self.min_flow, "minFlow")?;
        check_unit(self.max_flow, "maxFlow")?;
        check_pair(self.min_flow, self.max_flow, "flow")?;
        check_unit(self.min_wear, "minWear")?;
        check_unit(self.max_wear, "maxWear")?;
        check_pair(self.min_wear, self.max_wear, "wear")?;
        check_unit(self.min_sediment, "minSediment")?;
        check_unit(self.min_talus, "minTalus")?;
        check_unit(self.min_wetness, "minWetness")?;
        check_unit(self.max_wetness, "maxWetness")?;
        check_pair(self.min_wetness, self.max_wetness, "wetness")?;
        Ok(())
    }

    pub(crate) fn skips_roads(&self) -> bool {
        self.avoid_roads.unwrap_or(self.clear_paths)
    }

    pub(crate) fn check(
        &self,
        sample: &TerrainSurfaceSample,
    ) -> std::result::Result<(), SurfaceMaskReject> {
        if self.skips_roads() && sample.road_mask > 0.25 {
            return Err(SurfaceMaskReject::Path);
        }
        if self.min_flow.is_some_and(|lo| sample.flow < lo)
            || self.max_flow.is_some_and(|hi| sample.flow > hi)
            || self.min_wear.is_some_and(|lo| sample.wear < lo)
            || self.max_wear.is_some_and(|hi| sample.wear > hi)
            || self.min_sediment.is_some_and(|lo| sample.sediment < lo)
            || self.min_talus.is_some_and(|lo| sample.talus < lo)
            || self.min_wetness.is_some_and(|lo| sample.wetness < lo)
            || self.max_wetness.is_some_and(|hi| sample.wetness > hi)
            || self
                .cave_interior
                .is_some_and(|want| (sample.cave_interior > 0.25) != want)
            || self
                .overhang
                .is_some_and(|want| (sample.overhang > 0.25) != want)
        {
            return Err(SurfaceMaskReject::Mask);
        }
        if let Some(mat) = self.terrain_material
            && sample.dominant_material != mat
        {
            return Err(SurfaceMaskReject::Material);
        }
        if let Some(region) = self.terrain_region
            && !sample.regions.iter().any(|r| r == region)
        {
            return Err(SurfaceMaskReject::TerrainRegion);
        }
        Ok(())
    }
}

pub(crate) fn normalized_surface_normal(normal: [f32; 3]) -> DVec3 {
    let v = Vec3::from_array(normal).as_dvec3();
    let len_sq = v.length_squared();
    if len_sq.is_finite() && len_sq > 1e-12 {
        v / len_sq.sqrt()
    } else {
        DVec3::Y
    }
}

pub(crate) fn align_y_to_normal(normal: [f32; 3]) -> [f32; 4] {
    let n = normalized_surface_normal(normal);
    DQuat::from_rotation_arc(DVec3::Y, n)
        .normalize()
        .to_array()
        .map(|v| canonical(v as f32))
}

pub(crate) fn effective_slope_deg(sample: &TerrainSurfaceSample, mode: SurfaceMode) -> f32 {
    let n = normalized_surface_normal(sample.normal);
    match mode {
        SurfaceMode::Ceiling => ((-n.y).clamp(-1.0, 1.0)).acos().to_degrees() as f32,
        _ => {
            let from_normal = n.y.clamp(-1.0, 1.0).acos().to_degrees() as f32;
            if from_normal > 1e-3 || sample.slope_deg <= 0.0 {
                from_normal
            } else {
                sample.slope_deg
            }
        }
    }
}

pub(crate) fn select_surface_hit_indices(
    column: &[TerrainSurfaceSample],
    mode: SurfaceMode,
) -> Vec<usize> {
    if column.is_empty() {
        return Vec::new();
    }
    match mode {
        SurfaceMode::Top => vec![column.len() - 1],
        SurfaceMode::All => (0..column.len()).collect(),
        SurfaceMode::CaveFloor => column
            .iter()
            .enumerate()
            .filter(|(idx, hit)| {
                let ny = normalized_surface_normal(hit.normal).y;
                let under_roof = column[idx + 1..]
                    .iter()
                    .any(|above| normalized_surface_normal(above.normal).y < -0.25);
                ny > 0.25 && (hit.cave_interior > 0.25 || under_roof)
            })
            .map(|(idx, _)| idx)
            .collect(),
        SurfaceMode::Ceiling => column
            .iter()
            .enumerate()
            .filter(|(_, hit)| normalized_surface_normal(hit.normal).y < -0.25)
            .map(|(idx, _)| idx)
            .collect(),
    }
}

pub(crate) fn select_surface_hits<'a>(
    column: &'a [TerrainSurfaceSample],
    mode: SurfaceMode,
) -> Vec<&'a TerrainSurfaceSample> {
    select_surface_hit_indices(column, mode)
        .into_iter()
        .map(|idx| &column[idx])
        .collect()
}

pub(crate) fn clearance_sphere_center(
    translation: [f32; 3],
    normal: DVec3,
    radius: f32,
) -> [f32; 3] {
    if normal.y < -0.25 {
        [
            translation[0] + (normal.x as f32) * (radius + 0.001),
            translation[1] + (normal.y as f32) * (radius + 0.001),
            translation[2] + (normal.z as f32) * (radius + 0.001),
        ]
    } else {
        [translation[0], translation[1] + radius + 0.001, translation[2]]
    }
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
    /// Which 3D mesh terrain surface layer(s) to sample when mesh terrain is present.
    #[serde(default, skip_serializing_if = "SurfaceMode::is_top")]
    pub surface_mode: SurfaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_flow: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_flow: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wear: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wear: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_sediment: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_talus: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_wetness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wetness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cave_interior: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overhang: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain_material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain_region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avoid_roads: Option<bool>,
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
    #[serde(default, skip_serializing_if = "is_zero")]
    pub surface: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mask: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub material: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub terrain_region: u32,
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

#[derive(Clone, Copy)]
enum HitReject {
    Surface,
    Height,
    Path,
    Mask,
    Material,
    TerrainRegion,
    Water,
    Slope,
    Spacing,
    Body,
}

impl Scatter {
    fn surface_mask_filter(&self) -> SurfaceMaskFilter<'_> {
        SurfaceMaskFilter {
            min_flow: self.min_flow,
            max_flow: self.max_flow,
            min_wear: self.min_wear,
            max_wear: self.max_wear,
            min_sediment: self.min_sediment,
            min_talus: self.min_talus,
            min_wetness: self.min_wetness,
            max_wetness: self.max_wetness,
            cave_interior: self.cave_interior,
            overhang: self.overhang,
            terrain_material: self.terrain_material.as_deref(),
            terrain_region: self.terrain_region.as_deref(),
            avoid_roads: self.avoid_roads,
            clear_paths: self.clear_paths,
        }
    }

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
        self.build_inner(t, water, physics, water_field, None)
    }

    /// Build placements against `project`, automatically sampling 3D mesh
    /// terrain columns via [`world::terrain_surface`] when present and falling
    /// back to legacy [`Terrain`] otherwise.
    pub fn build_for_project(
        &self,
        project: &Project,
        physics: Option<&Physics>,
    ) -> Result<ScatterResult> {
        let water_field = world::plugin::services::static_water_field(project, physics);
        self.build_inner(
            project.game.terrain(),
            project.game.environment.water_y,
            physics,
            Some(water_field.as_ref()),
            Some(project),
        )
    }

    pub fn build_with_project(
        &self,
        project: &Project,
        water: f32,
        physics: Option<&Physics>,
        water_field: Option<&dyn world::plugin::services::WaterField>,
    ) -> Result<ScatterResult> {
        self.build_inner(
            project.game.terrain(),
            water,
            physics,
            water_field,
            Some(project),
        )
    }

    fn build_inner(
        &self,
        t: &Terrain,
        water: f32,
        physics: Option<&Physics>,
        water_field: Option<&dyn world::plugin::services::WaterField>,
        project: Option<&Project>,
    ) -> Result<ScatterResult> {
        t.validate()?;
        let mask_filter = self.surface_mask_filter();
        mask_filter.validate()?;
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
        let mesh_project = project.filter(|p| terrain_surface::has_mesh_terrain(p));

        if let Some(proj) = mesh_project {
            let mut cells3: BTreeMap<(i32, i32), Vec<DVec3>> = BTreeMap::new();
            let spacing_3d = !self.surface_mode.is_top();
            for index in 0..self.count as u32 {
                let slot = self.state.cursor + index;
                let mut stream = root.fork(slot);
                let scale = range(self.scale, stream.unit()?) as f32;
                let yaw = range(self.yaw_degrees, stream.unit()?).to_radians();
                let variation = stream.integer(i32::MIN, i32::MAX)? as u32;
                for attempt in 0..self.attempts {
                    result.attempts += 1;
                    let x = range([x0, x1], stream.unit()?) as f32;
                    let z = range([z0, z1], stream.unit()?) as f32;
                    let point = DVec2::new(f64::from(x), f64::from(z));
                    if !masks.is_empty()
                        && !masks.iter().any(|poly| poly.contains(point.to_array()))
                    {
                        result.rejected.region += 1;
                        continue;
                    }
                    let column = terrain_surface::sample_column(proj, x, z);
                    if column.is_empty() {
                        result.rejected.hole += 1;
                        continue;
                    }
                    let mode_hits = select_surface_hits(&column, self.surface_mode);
                    if mode_hits.is_empty() {
                        result.rejected.surface += 1;
                        continue;
                    }
                    let cell = (spacing > 0.).then(|| {
                        let [i, j] = (point / spacing).floor().to_array().map(|v| v as i32);
                        (i, j)
                    });
                    let mut valid_hits: Vec<([f32; 3], DVec3, DVec3)> = Vec::new();
                    let mut first_reject: Option<HitReject> = None;
                    for hit in mode_hits {
                        let height = hit.point[1];
                        if self
                            .height_range
                            .is_some_and(|[lo, hi]| height < lo || height > hi)
                        {
                            first_reject.get_or_insert(HitReject::Height);
                            continue;
                        }
                        if let Err(reason) = mask_filter.check(hit) {
                            first_reject.get_or_insert(match reason {
                                SurfaceMaskReject::Path => HitReject::Path,
                                SurfaceMaskReject::Mask => HitReject::Mask,
                                SurfaceMaskReject::Material => HitReject::Material,
                                SurfaceMaskReject::TerrainRegion => HitReject::TerrainRegion,
                            });
                            continue;
                        }
                        if self.max_water_depth.is_some_and(|limit| {
                            water.rest_height(x, z).is_some_and(|h| h - height > limit)
                        }) {
                            first_reject.get_or_insert(HitReject::Water);
                            continue;
                        }
                        if self.max_slope_degrees.is_some_and(|max| {
                            effective_slope_deg(hit, self.surface_mode) > max + 1e-4
                        }) {
                            first_reject.get_or_insert(HitReject::Slope);
                            continue;
                        }
                        let pt3 = DVec3::new(f64::from(x), f64::from(height), f64::from(z));
                        if let Some((i, j)) = cell {
                            let sp2 = spacing * spacing;
                            let close = (i - 1..=i + 1).any(|a| {
                                (j - 1..=j + 1).any(|b| {
                                    cells3.get(&(a, b)).is_some_and(|v| {
                                        v.iter().any(|&p| {
                                            if spacing_3d {
                                                p.distance_squared(pt3) < sp2
                                            } else {
                                                DVec2::new(p.x, p.z).distance_squared(point) < sp2
                                            }
                                        })
                                    })
                                })
                            });
                            if close {
                                first_reject.get_or_insert(HitReject::Spacing);
                                continue;
                            }
                        }
                        let normal = normalized_surface_normal(hit.normal);
                        let translation = [x, height + self.offset, z];
                        if let (Some(r), Some(scene)) = (self.clearance, blockers.as_ref()) {
                            let overlap = PhysicsQuery::Overlap {
                                shape: Shape::Sphere { radius: r },
                                translation: clearance_sphere_center(translation, normal, r),
                                rotation: [0., 0., 0., 1.],
                                filter: QueryFilter {
                                    limit: 1,
                                    terrain: false,
                                    ..self.filter.clone()
                                },
                            };
                            if !scene.query(t, &overlap)?.is_empty() {
                                first_reject.get_or_insert(HitReject::Body);
                                continue;
                            }
                        }
                        valid_hits.push((translation, normal, pt3));
                    }
                    if valid_hits.is_empty() {
                        match first_reject.unwrap_or(HitReject::Surface) {
                            HitReject::Surface => result.rejected.surface += 1,
                            HitReject::Height => result.rejected.height += 1,
                            HitReject::Path => result.rejected.path += 1,
                            HitReject::Mask => result.rejected.mask += 1,
                            HitReject::Material => result.rejected.material += 1,
                            HitReject::TerrainRegion => result.rejected.terrain_region += 1,
                            HitReject::Water => result.rejected.water += 1,
                            HitReject::Slope => result.rejected.slope += 1,
                            HitReject::Spacing => result.rejected.spacing += 1,
                            HitReject::Body => result.rejected.body += 1,
                        }
                        continue;
                    }
                    let pick = ((variation as usize).wrapping_add(attempt as usize))
                        % valid_hits.len();
                    let (translation, normal, pt3) = valid_hits[pick];
                    if let Some(cell) = cell {
                        cells3.entry(cell).or_default().push(pt3);
                    }
                    let up = if self.align_normal {
                        DQuat::from_rotation_arc(DVec3::Y, normal)
                    } else {
                        DQuat::IDENTITY
                    };
                    let q = (up * spin(DVec3::Y, yaw)).normalize();
                    let transform = Transform {
                        translation,
                        rotation: q.to_array().map(|v| canonical(v as f32)),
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
            return Ok(result);
        }

        // Legacy heightfield / landscape Terrain path (100% preserved).
        let mut cells: BTreeMap<(i32, i32), Vec<DVec2>> = BTreeMap::new();
        let floor_y = self
            .max_slope_degrees
            .map(|v| DVec2::from_angle(f64::from(v).to_radians()).x);
        let skip_paths = mask_filter.skips_roads();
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
                if skip_paths && t.road(x, z) < 1. {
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

#[cfg(test)]
pub(crate) mod mesh_terrain_tests {
    use super::*;
    use serde_json::json;
    use world::terrain_surface::{TerrainSurfaceHost, TerrainSurfaceSample};

    const TEST_MESH_DOC: &str = "__pcg_test_mesh_terrain__";

    struct SyntheticPcgMeshHost;

    impl TerrainSurfaceHost for SyntheticPcgMeshHost {
        fn has_mesh_terrain(&self, project: &Project) -> bool {
            project.documents.contains_key(TEST_MESH_DOC)
        }

        fn sample_column(&self, project: &Project, x: f32, z: f32) -> Vec<TerrainSurfaceSample> {
            if !self.has_mesh_terrain(project) || x > 16.0 || x < -20.0 || z.abs() > 20.0 {
                return Vec::new();
            }
            if x < -12.0 {
                // Single-surface open outer plain (no cave, no ceiling).
                return vec![TerrainSurfaceSample {
                    point: [x, 10.0, z],
                    normal: [0.0, 1.0, 0.0],
                    slope_deg: 0.0,
                    curvature: 0.0,
                    dominant_material: "grass".into(),
                    walkable: true,
                    flow: 0.2,
                    wear: 0.1,
                    sediment: 0.2,
                    talus: 0.0,
                    wetness: 0.3,
                    sky_occlusion: 0.0,
                    cave_interior: 0.0,
                    overhang: 0.0,
                    road_mask: 0.0,
                    regions: vec!["outer_plain".into()],
                }];
            }

            let on_road = z.abs() <= 2.0;
            let cave_floor = TerrainSurfaceSample {
                point: [x, 2.0, z],
                normal: [0.0, 1.0, 0.0],
                slope_deg: 0.0,
                curvature: -0.25,
                dominant_material: "moss".into(),
                walkable: true,
                flow: 0.7,
                wear: 0.2,
                sediment: 0.8,
                talus: 0.1,
                wetness: 0.85,
                sky_occlusion: 0.95,
                cave_interior: 0.95,
                overhang: 0.0,
                road_mask: 0.0,
                regions: vec!["smuggler_cave".into()],
            };

            // Slightly tilted ceiling on x > 6 (~37 deg from -Y) vs flat ceiling elsewhere (0 deg).
            let ceiling_normal = if x > 6.0 {
                [0.6, -0.8, 0.0]
            } else {
                [0.0, -1.0, 0.0]
            };
            let cave_ceiling = TerrainSurfaceSample {
                point: [x, 8.0, z],
                normal: ceiling_normal,
                slope_deg: 180.0,
                curvature: 0.3,
                dominant_material: "rock".into(),
                walkable: false,
                flow: 0.0,
                wear: 0.6,
                sediment: 0.0,
                talus: 0.0,
                wetness: 0.5,
                sky_occlusion: 1.0,
                cave_interior: 0.95,
                overhang: 1.0,
                road_mask: 0.0,
                regions: vec!["smuggler_cave".into()],
            };

            let top = if x < 0.0 {
                TerrainSurfaceSample {
                    point: [x, 18.0, z],
                    normal: [0.0, 1.0, 0.0],
                    slope_deg: 5.0,
                    curvature: 0.05,
                    dominant_material: if on_road { "gravel" } else { "grass" }.into(),
                    walkable: true,
                    flow: 0.75,
                    wear: 0.15,
                    sediment: 0.65,
                    talus: 0.1,
                    wetness: 0.7,
                    sky_occlusion: 0.0,
                    cave_interior: 0.0,
                    overhang: 0.0,
                    road_mask: if on_road { 0.9 } else { 0.0 },
                    regions: vec!["meadow".into()],
                }
            } else {
                let s = std::f32::consts::FRAC_1_SQRT_2;
                TerrainSurfaceSample {
                    point: [x, 18.0, z],
                    normal: [s, s, 0.0],
                    slope_deg: 45.0,
                    curvature: 0.4,
                    dominant_material: if on_road { "gravel" } else { "scree" }.into(),
                    walkable: false,
                    flow: 0.1,
                    wear: 0.85,
                    sediment: 0.1,
                    talus: 0.8,
                    wetness: 0.1,
                    sky_occlusion: 0.1,
                    cave_interior: 0.0,
                    overhang: 0.0,
                    road_mask: if on_road { 0.9 } else { 0.0 },
                    regions: vec!["high_ridge".into()],
                }
            };

            vec![cave_floor, cave_ceiling, top]
        }
    }

    pub(crate) fn mesh_project() -> Project {
        terrain_surface::register_terrain_surface_host(SyntheticPcgMeshHost);
        let mut p = engine::project::template("blank").expect("blank project");
        p.game.terrain = Some(world::Terrain {
            form: world::Landform::Flat,
            elevation: 0.0,
            ..Default::default()
        });
        p.documents
            .insert(TEST_MESH_DOC.into(), json!({"id": "synthetic_cave"}));
        p
    }

    fn decode_scatter(v: serde_json::Value) -> Scatter {
        serde_json::from_value(v).expect("valid scatter JSON")
    }

    #[test]
    fn scatter_samples_top_cave_floor_ceiling_and_all_3d_surfaces() {
        let p = mesh_project();

        // 1. Default surfaceMode ("top") lands exclusively on y = 18.0.
        let top_spec = decode_scatter(json!({
            "state": {"seed": 11, "stream": "top"},
            "bounds": [-10, -10, 10, 10],
            "count": 40,
            "alignNormal": true
        }));
        let top = top_spec.build_for_project(&p, None).unwrap();
        assert_eq!(top.placements.len(), 40);
        for pl in &top.placements {
            assert!((pl.transform.translation[1] - 18.0).abs() < 1e-4);
            let up = DQuat::from_array(pl.transform.rotation.map(f64::from)) * DVec3::Y;
            if pl.transform.translation[0] >= 0.0 {
                assert!((up.y - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-4);
            } else {
                assert!((up.y - 1.0).abs() < 1e-4);
            }
        }

        // 2. surfaceMode: "all" populates cave floor (y=2), ceiling (y=8), and top (y=18).
        let all_spec = decode_scatter(json!({
            "state": {"seed": 12, "stream": "all"},
            "bounds": [-10, -10, 10, 10],
            "count": 90,
            "spacing": 1.0,
            "surfaceMode": "all"
        }));
        let all = all_spec.build_for_project(&p, None).unwrap();
        assert!(all.placements.len() >= 60);
        let has_floor = all.placements.iter().any(|pl| (pl.transform.translation[1] - 2.0).abs() < 1e-4);
        let has_ceiling = all.placements.iter().any(|pl| (pl.transform.translation[1] - 8.0).abs() < 1e-4);
        let has_top = all.placements.iter().any(|pl| (pl.transform.translation[1] - 18.0).abs() < 1e-4);
        assert!(has_floor && has_ceiling && has_top, "expected hits across all 3 vertical layers");

        // 3. surfaceMode: "caveFloor" selects only y = 2.0 and rejects outer_plain columns.
        let floor_spec = decode_scatter(json!({
            "state": {"seed": 13, "stream": "cave"},
            "bounds": [-19, -10, 10, 10],
            "count": 40,
            "surfaceMode": "caveFloor"
        }));
        let floor = floor_spec.build_for_project(&p, None).unwrap();
        assert!(!floor.placements.is_empty());
        assert!(floor.rejected.surface > 0);
        for pl in &floor.placements {
            assert!((pl.transform.translation[1] - 2.0).abs() < 1e-4);
            assert!(pl.transform.translation[0] >= -12.0);
        }

        // 4. surfaceMode: "ceiling" aligns +Y downward (-Y) and enforces ceiling maxSlopeDegrees.
        let ceil_spec = decode_scatter(json!({
            "state": {"seed": 14, "stream": "stalactites"},
            "bounds": [-10, -10, 10, 10],
            "count": 40,
            "surfaceMode": "ceiling",
            "alignNormal": true,
            "maxSlopeDegrees": 20.0
        }));
        let ceil = ceil_spec.build_for_project(&p, None).unwrap();
        assert!(!ceil.placements.is_empty());
        assert!(ceil.rejected.slope > 0, "tilted ceiling at x > 6 should be rejected");
        for pl in &ceil.placements {
            assert!((pl.transform.translation[1] - 8.0).abs() < 1e-4);
            assert!(pl.transform.translation[0] <= 6.0);
            let q = DQuat::from_array(pl.transform.rotation.map(f64::from));
            assert!((q.length() - 1.0).abs() < 1e-5);
            let up = q * DVec3::Y;
            assert!(up.y < -0.99, "expected downward ceiling alignment, got {up:?}");
        }
    }

    #[test]
    fn scatter_filters_erosion_masks_material_region_roads_and_holes() {
        let p = mesh_project();

        // Flow + sediment + wetness + region + road avoidance selects meadow off-road cells only.
        let meadow_spec = decode_scatter(json!({
            "state": {"seed": 21, "stream": "meadow"},
            "bounds": [-10, -10, 18, 10],
            "count": 50,
            "minFlow": 0.5,
            "maxFlow": 0.9,
            "minSediment": 0.5,
            "minWetness": 0.6,
            "maxWetness": 0.9,
            "terrainRegion": "meadow",
            "terrainMaterial": "grass",
            "avoidRoads": true
        }));
        let meadow = meadow_spec.build_for_project(&p, None).unwrap();
        assert!(!meadow.placements.is_empty());
        assert!(meadow.rejected.hole > 0, "x > 16 void must count as hole");
        assert!(meadow.rejected.path > 0, "|z| <= 2 road must count as path");
        assert!(meadow.rejected.mask > 0, "x >= 0 dry ridge must count as mask rejection");
        for pl in &meadow.placements {
            let [x, y, z] = pl.transform.translation;
            assert!(x < 0.0 && z.abs() > 2.0 && (y - 18.0).abs() < 1e-4);
        }

        // Wear + talus + scree material selects x >= 0 steep ridge off-road.
        let scree_spec = decode_scatter(json!({
            "state": {"seed": 22, "stream": "scree"},
            "bounds": [-10, -10, 10, 10],
            "count": 40,
            "minWear": 0.7,
            "maxWear": 1.0,
            "minTalus": 0.6,
            "terrainMaterial": "scree",
            "avoidRoads": true
        }));
        let scree = scree_spec.build_for_project(&p, None).unwrap();
        assert!(!scree.placements.is_empty());
        for pl in &scree.placements {
            let [x, y, z] = pl.transform.translation;
            assert!(x >= 0.0 && z.abs() > 2.0 && (y - 18.0).abs() < 1e-4);
        }

        // Volumetric boolean masks under surfaceMode: "all".
        let cave_no_overhang = decode_scatter(json!({
            "state": {"seed": 23, "stream": "mushrooms"},
            "bounds": [-10, -10, 10, 10],
            "count": 30,
            "surfaceMode": "all",
            "caveInterior": true,
            "overhang": false
        }))
        .build_for_project(&p, None)
        .unwrap();
        assert_eq!(cave_no_overhang.placements.len(), 30);
        for pl in &cave_no_overhang.placements {
            assert!((pl.transform.translation[1] - 2.0).abs() < 1e-4);
        }

        // Invalid mask ranges are rejected cleanly.
        let bad_flow = decode_scatter(json!({
            "state": {"seed": 1, "stream": "bad"},
            "bounds": [-5, -5, 5, 5],
            "count": 5,
            "minFlow": 0.8,
            "maxFlow": 0.2
        }));
        assert!(bad_flow.build_for_project(&p, None).is_err());

        // Legacy fallback when project has no mesh terrain document.
        let mut legacy = world::fixtures::example();
        legacy.scene.entities.clear();
        let plain_spec = decode_scatter(json!({
            "state": {"seed": 77, "stream": "legacy"},
            "bounds": [-5, -5, 5, 5],
            "count": 16
        }));
        let a = plain_spec.build(legacy.game.terrain(), legacy.game.environment.water_y, None).unwrap();
        let b = plain_spec.build_for_project(&legacy, None).unwrap();
        assert_eq!(a, b);
    }
}
