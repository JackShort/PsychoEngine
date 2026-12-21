use super::*;
#[path = "query_index.rs"]
mod index;
pub use index::QueryIndex;
pub(crate) use index::{FrameQueries, ScanStats};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum PhysicsQuery {
    Ray {
        origin: [f32; 3],
        direction: [f32; 3],
        distance: f32,
        #[serde(default)]
        filter: QueryFilter,
    },
    Sweep {
        shape: Shape,
        translation: [f32; 3],
        #[serde(default = "identity")]
        rotation: [f32; 4],
        displacement: [f32; 3],
        #[serde(default)]
        filter: QueryFilter,
    },
    Overlap {
        shape: Shape,
        translation: [f32; 3],
        #[serde(default = "identity")]
        rotation: [f32; 4],
        #[serde(default)]
        filter: QueryFilter,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryFilter {
    pub layer: u32,
    pub mask: u32,
    pub ignore: Option<String>,
    pub sensors: bool,
    pub terrain: bool,
    pub limit: usize,
}
impl Default for QueryFilter {
    fn default() -> Self {
        Self {
            layer: u32::MAX,
            mask: u32::MAX,
            ignore: None,
            sensors: false,
            terrain: true,
            limit: 64,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hit {
    pub id: String,
    pub sensor: bool,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub fraction: f32,
    pub penetration: f32,
    /// Physical surface identifier resolved from triangle -> part -> body (or terrain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Zero-based triangle index for `Shape::Mesh` hits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triangle: Option<u32>,
    /// Zero-based part index for `Shape::Compound` hits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
    /// Zero-based piece/section index for multi-section `Shape::Mesh` hits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<u32>,
    /// Barycentric-interpolated UV coordinates for `Shape::Mesh` hits when UVs are present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<[f32; 2]>,
}
use super::geometry::{self, CAST_EPS, Cast, Collider, Motion, surface};

impl Hit {
    pub(super) fn valid(&self) -> bool {
        (self.id == GROUND_ID || valid_id(&self.id))
            && bounded(self.point, MAX_POSITION * 2.)
            && (vec(self.normal).length_squared() - 1.).abs() < 0.001
            && (0.0..=MAX_POSITION * 2.).contains(&self.distance)
            && (0.0..=1.).contains(&self.fraction)
            && (0.0..=MAX_POSITION * 2.).contains(&self.penetration)
            && self
                .surface
                .as_deref()
                .is_none_or(|s| valid_surface(s) || (self.id == GROUND_ID && valid_id(s)))
            && self.triangle.is_none_or(|t| (t as usize) < MAX_MESH_TRIANGLES)
            && self.part.is_none_or(|p| (p as usize) < convex::MAX_PARTS)
            && self.section.is_none_or(|s| s <= u32::from(u16::MAX))
            && self.uv.is_none_or(valid_uv)
    }
}

/// Exact barycentric weights `(wa, wb, wc)` of the closest point on triangle
/// `(a, b, c)` to `p`, with `wa, wb, wc >= 0` and `wa + wb + wc == 1`.
fn triangle_barycentric(p: V, a: V, b: V, c: V) -> [f64; 3] {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0. && d2 <= 0. {
        return [1., 0., 0.];
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0. && d4 <= d3 {
        return [0., 1., 0.];
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        let v = d1 / (d1 - d3);
        return [1. - v, v, 0.];
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0. && d5 <= d6 {
        return [0., 0., 1.];
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        let w = d2 / (d2 - d6);
        return [1. - w, 0., w];
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0. && (d4 - d3) >= 0. && (d5 - d6) >= 0. {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0., 1. - w, w];
    }

    let denom = va + vb + vc;
    if denom <= 0. {
        return [1. / 3., 1. / 3., 1. / 3.];
    }
    let inv = 1. / denom;
    let v = vb * inv;
    let w = vc * inv;
    [1. - v - w, v, w]
}

fn mesh_uv(body: &Body, other: Collider, tri: u32, world_point: V) -> Option<[f32; 2]> {
    if body.uvs.is_empty() {
        return None;
    }
    let Shape::Mesh {
        vertices,
        triangles,
    } = &body.shape
    else {
        return None;
    };
    let indices = *triangles.get(tri as usize)?;
    let local_p = other.q.conjugate() * (world_point - other.p);
    let [a, b, c] = indices.map(|i| vec(vertices[usize::from(i)]));
    let [wa, wb, wc] = triangle_barycentric(local_p, a, b, c);
    let [ua, ub, uc] = indices.map(|i| body.uvs[usize::from(i)]);
    let u = zero((f64::from(ua[0]) * wa + f64::from(ub[0]) * wb + f64::from(uc[0]) * wc) as f32);
    let v = zero((f64::from(ua[1]) * wa + f64::from(ub[1]) * wb + f64::from(uc[1]) * wc) as f32);
    Some([u, v])
}

fn body_surface(body: &Body, triangle: Option<u32>, part: Option<u32>) -> Option<String> {
    if let Some(t) = triangle {
        if let Some(idx) = body.triangle_surfaces.get(t as usize).copied()
            && idx != NO_SURFACE
        {
            return body.surfaces.get(usize::from(idx)).cloned();
        }
        return body.surface.clone();
    }
    if let Some(p) = part {
        if let Some(Some(s)) = body.part_surfaces.get(p as usize) {
            return Some(s.clone());
        }
        return body.surface.clone();
    }
    body.surface.clone()
}

fn terrain_surface(
    terrain: &Terrain,
    fallback: Option<&str>,
    point: V,
    normal: V,
) -> Option<String> {
    if let Some(s) = &terrain.surfaces {
        let (x, z) = (point.x as f32, point.z as f32);
        if let Some(rock) = &s.rock
            && normal.y < 0.73
        {
            return Some(rock.material.clone());
        }
        if let Some(shore) = &s.shore
            && (terrain.water != crate::Water::Dry || terrain.hydrology.is_some())
            && terrain.bank(x, z, 0.) < 0.6
        {
            return Some(shore.material.clone());
        }
        if let Some(trail) = &s.trail
            && terrain.road(x, z) < 1.0
        {
            return Some(trail.material.clone());
        }
        return Some(s.ground.material.clone());
    }
    fallback.map(str::to_owned)
}
#[derive(Clone, Copy)]
pub(super) enum ScanTime<'a> {
    Current,
    Indexed(&'a QueryIndex<'a>),
    Frame(&'a FrameQueries, bool),
    Target,
}
impl ScanTime<'_> {
    pub fn collider(self, e: &Entry) -> Collider<'_> {
        let now = Collider::from_entry(e);
        if !matches!(self, Self::Target | Self::Frame(_, true))
            || e.body.kind != BodyKind::Kinematic
        {
            return now;
        }
        if let Some((t, r)) = e.target {
            Collider {
                p: vec(t),
                q: quat(r),
                ..now
            }
        } else {
            now.moved(
                vec(e.pose.velocity),
                vec(e.pose.angular_velocity),
                1. / f64::from(crate::HZ),
            )
        }
    }
}

impl Physics {
    /// Nearest hit for each matching collider, sorted by distance, descending
    /// penetration and then stable ID. Sweeps keep the supplied orientation.
    pub fn query(&self, terrain: &Terrain, query: &PhysicsQuery) -> Result<Vec<Hit>> {
        self.query_at(terrain, query, ScanTime::Current)
    }
    fn query_at(
        &self,
        terrain: &Terrain,
        query: &PhysicsQuery,
        time: ScanTime<'_>,
    ) -> Result<Vec<Hit>> {
        use PhysicsQuery::*;
        let point = Shape::Sphere { radius: 0. };
        let (shape, translation, rotation, travel, filter) = match query {
            Ray {
                origin,
                direction,
                distance,
                filter,
            } => {
                if !bounded(*direction, MAX_POSITION) || !(0.0..=MAX_POSITION).contains(distance) {
                    return Err(
                        "Ray requires a finite direction and nonnegative distance up to 100 km"
                            .into(),
                    );
                }
                if let Some(plane) = self.config().plane {
                    plane.linear(*direction)?;
                }
                let unit = vec(*direction)
                    .try_normalize()
                    .ok_or("Ray direction must be nonzero")?;
                (
                    &point,
                    *origin,
                    IDENTITY,
                    unit * f64::from(*distance),
                    filter,
                )
            }
            Sweep {
                shape,
                translation,
                rotation,
                displacement,
                filter,
            } => {
                if !shape.solid() {shape.validate()?;}
                if !bounded(*displacement, MAX_POSITION) {
                    return Err("Invalid sweep displacement".into());
                }
                (shape, *translation, *rotation, vec(*displacement), filter)
            }
            Overlap {
                shape,
                translation,
                rotation,
                filter,
            } => {
                if !shape.solid() {shape.validate()?;}
                (shape, *translation, *rotation, V::ZERO, filter)
            }
        };
        check_transform(translation, rotation)?;
        if let Some(plane) = self.config().plane {
            if shape.solid() {return Err("Convex, compound, cylinder and cone queries require a 3D world".into())}
            plane.rotation(rotation)?;
            plane.linear(arr(travel))?;
        }
        if matches!(shape, Shape::Mesh { .. }) {
            return Err("Sweep and overlap require a convex shape or a compound of convex solids, cylinders and cones".into());
        }
        // A guest casting its own bound shape already has a validated,
        // immutable topology. An arbitrary JSON query still passes exactly
        // the same validation unless it matches that body point for point.
        let cached = if shape.solid() {
            filter.ignore.as_ref().and_then(|id| self.0.bodies.get(id))
                .filter(|e| &e.body.shape == shape)
                .and_then(|e| e.body.hull())
        } else { None };
        let hull = if cached.is_none() { convex::prepare(shape)? } else { None };
        let collider = Collider {
            shape,
            hull: cached.or(hull.as_deref()),
            tree: None,
            p: vec(translation),
            q: quat(rotation),
        };
        self.scan(terrain, collider, travel, filter, time, |_| true)
    }

    pub(super) fn scan(
        &self,
        terrain: &Terrain,
        collider: Collider,
        travel: V,
        filter: &QueryFilter,
        time: ScanTime,
        keep: impl Fn(&Hit) -> bool,
    ) -> Result<Vec<Hit>> {
        let limit_cap = self.max_bodies().saturating_add(1);
        if !(1..=limit_cap).contains(&filter.limit)
            || filter
                .ignore
                .as_ref()
                .is_some_and(|s| s != GROUND_ID && !valid_id(s))
        {
            return Err(format!(
                "Expected a valid ignore ID and hit limit 1–{limit_cap}"
            ));
        }
        let motion = Motion {
            collider,
            travel,
            spin: V::ZERO,
            center: V::ZERO,
        };
        let plane = self.config().plane;
        let bounds = motion.bounds_in(plane).grow(CAST_EPS);
        let length = travel.length();
        let mut hits = vec![];
        let as_body_hit = |id: &str, body: &Body, other: Collider, hit: Cast| {
            let c = hit.contact;
            let on_b = c.on_b();
            let triangle = hit.feature.triangle();
            let part = hit.feature.part();
            let section = triangle
                .and_then(|t| body.triangle_sections.get(t as usize).copied())
                .map(u32::from);
            let uv = triangle.and_then(|t| mesh_uv(body, other, t, on_b));
            Hit {
                id: id.to_owned(),
                sensor: body.sensor,
                point: arr(on_b),
                normal: arr(c.n),
                distance: zero((length * hit.fraction) as f32),
                fraction: zero(hit.fraction as f32),
                penetration: zero((-c.gap).max(0.) as f32),
                surface: body_surface(body, triangle, part),
                triangle,
                part,
                section,
                uv,
            }
        };
        let terrain_fallback = self.config().terrain_surface.as_deref();
        let as_terrain_hit = |hit: Cast| {
            let c = hit.contact;
            let on_b = c.on_b();
            Hit {
                id: GROUND_ID.to_owned(),
                sensor: false,
                point: arr(on_b),
                normal: arr(c.n),
                distance: zero((length * hit.fraction) as f32),
                fraction: zero(hit.fraction as f32),
                penetration: zero((-c.gap).max(0.) as f32),
                surface: terrain_surface(terrain, terrain_fallback, on_b, c.n),
                triangle: None,
                part: None,
                section: None,
                uv: None,
            }
        };
        let mut candidate = |id: &str, e: &Entry| {
            if !e.pose.enabled
                || filter.ignore.as_deref() == Some(id)
                || (!filter.sensors && e.body.sensor)
                || e.body.layer & filter.mask == 0
                || e.body.mask & filter.layer == 0
            {
                return;
            }
            let other = time.collider(e);
            if !bounds.intersects(other.bounds_in(plane)) {
                return;
            }
            let hit = if length == 0. {
                geometry::contacts_in(collider, other, CAST_EPS, plane)
                    .deepest_feature()
                    .map(|(contact, feature)| Cast {
                        fraction: 0.,
                        contact,
                        feature,
                    })
            } else {
                geometry::cast_in(motion, Motion::still(other), plane, |h| {
                    keep(&as_body_hit(id, &e.body, other, h))
                })
            };
            if let Some(h) = hit {
                let candidate = as_body_hit(id, &e.body, other, h);
                if length > 0. || keep(&candidate) {
                    hits.push(candidate);
                }
            }
        };
        match time {
            ScanTime::Indexed(index) => index.visit(bounds, &mut candidate),
            ScanTime::Frame(index, _) => index.visit(self, bounds, &mut candidate),
            _ => {
                for (id, e) in &self.0.bodies {
                    candidate(id, e)
                }
            }
        }
        if plane.is_none()
            && filter.terrain
            && filter.ignore.as_deref() != Some(GROUND_ID)
            && filter.mask & self.config().terrain_layer != 0
            && filter.layer != 0
        {
            surface::check(terrain)?;
            if let Some(h) = surface::cast(motion, terrain, |hit| keep(&as_terrain_hit(hit))) {
                hits.push(as_terrain_hit(h));
            }
        }
        hits.sort_unstable_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then_with(|| b.penetration.total_cmp(&a.penetration))
                .then_with(|| a.id.cmp(&b.id))
        });
        hits.truncate(filter.limit);
        Ok(hits)
    }
}
