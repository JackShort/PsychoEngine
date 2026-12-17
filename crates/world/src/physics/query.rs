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
    }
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
                if !matches!(shape,Shape::Convex {..} | Shape::Compound {..}) {shape.validate()?;}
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
                if !matches!(shape,Shape::Convex {..} | Shape::Compound {..}) {shape.validate()?;}
                (shape, *translation, *rotation, V::ZERO, filter)
            }
        };
        check_transform(translation, rotation)?;
        if let Some(plane) = self.config().plane {
            if matches!(shape,Shape::Convex {..} | Shape::Compound {..}) {return Err("Convex and compound queries require a 3D world".into())}
            plane.rotation(rotation)?;
            plane.linear(arr(travel))?;
        }
        if matches!(shape, Shape::Mesh { .. }) {
            return Err("Sweep and overlap require a convex shape or a compound of convex solids".into());
        }
        // A guest casting its own bound shape already has a validated,
        // immutable topology. An arbitrary JSON query still passes exactly
        // the same validation unless it matches that body point for point.
        let cached = if matches!(shape, Shape::Convex { .. } | Shape::Compound { .. }) {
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
        if !(1..=MAX_BODIES + 1).contains(&filter.limit)
            || filter
                .ignore
                .as_ref()
                .is_some_and(|s| s != GROUND_ID && !valid_id(s))
        {
            return Err(format!(
                "Expected a valid ignore ID and hit limit 1–{}",
                MAX_BODIES + 1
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
        let as_hit = |id: &str, sensor: bool, hit: Cast| {
            let c = hit.contact;
            Hit {
                id: id.to_owned(),
                sensor,
                point: arr(c.on_b()),
                normal: arr(c.n),
                distance: (length * hit.fraction) as f32,
                fraction: hit.fraction as f32,
                penetration: zero((-c.gap).max(0.) as f32),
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
                    .deepest()
                    .map(|contact| Cast {
                        fraction: 0.,
                        contact,
                    })
            } else {
                geometry::cast_in(motion, Motion::still(other), plane, |h| {
                    keep(&as_hit(id, e.body.sensor, h))
                })
            };
            if let Some(h) = hit {
                let candidate = as_hit(id, e.body.sensor, h);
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
            if let Some(h) =
                surface::cast(motion, terrain, |hit| keep(&as_hit(GROUND_ID, false, hit)))
            {
                hits.push(as_hit(GROUND_ID, false, h));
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
