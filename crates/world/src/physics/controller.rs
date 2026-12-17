//! Kinematic locomotion. The exact same procedure serves a preview query and a
//! queued BodyAction, so a navigation planner can exercise the real controller.
use super::geometry::Collider;
use super::query::ScanTime;
use super::*;

const SKIN: f64 = 0.00012;
const MAX_HITS: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct CharacterMove {
    /// Requested world-space displacement for this tick, including jumps.
    pub displacement: [f32; 3],
    pub step_height: f32,
    pub snap_distance: f32,
    pub max_slope_degrees: f32,
    pub carry: bool,
    pub max_slides: u8,
}
impl Default for CharacterMove {
    fn default() -> Self {
        Self {
            displacement: [0.; 3],
            step_height: 0.3,
            snap_distance: 0.08,
            max_slope_degrees: 50.,
            carry: true,
            max_slides: 5,
        }
    }
}
impl CharacterMove {
    pub fn validate(&self) -> Result<()> {
        if !bounded(self.displacement, MAX_SPEED / crate::HZ as f32)
            || !(0.0..=2.).contains(&self.step_height)
            || !(0.0..=2.).contains(&self.snap_distance)
            || !(0.0..=89.).contains(&self.max_slope_degrees)
            || !(1..=8).contains(&self.max_slides)
        {
            return Err("Expected a finite one-tick move, stepHeight and snapDistance 0–2 m, maxSlopeDegrees 0–89 and maxSlides 1–8".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Movement {
    pub translation: [f32; 3],
    pub displacement: [f32; 3],
    pub grounded: bool,
    pub support: Option<String>,
    pub normal: [f32; 3],
    pub stepped: bool,
    pub blocked: bool,
    pub hits: Vec<Hit>,
}
impl Movement {
    pub(super) fn validate(&self) -> Result<()> {
        if !bounded(self.translation, MAX_POSITION)
            || !bounded(self.displacement, MAX_SPEED / crate::HZ as f32 + 0.01)
            || self.grounded != self.support.is_some()
            || !bounded(self.normal, 1.001)
            || self
                .support
                .as_deref()
                .is_some_and(|s| s != GROUND_ID && !valid_id(s))
            || self.hits.len() > MAX_HITS
            || self.hits.iter().any(|h| !h.valid())
        {
            return Err("Invalid character movement report".into());
        }
        Ok(())
    }
}

struct Controller<'a> {
    physics: &'a Physics,
    cache: Option<&'a FrameQueries>,
    entry: &'a Entry,
    facing: Q,
    terrain: &'a Terrain,
    request: &'a CharacterMove,
    filter: QueryFilter,
    floor_y: f64,
}
impl<'a> Controller<'a> {
    fn first(&self, p: V, d: V, time: ScanTime, ignore: Option<&str>) -> Result<Option<Hit>> {
        let shape = Collider {
            shape: &self.entry.body.shape,
            tree: self.entry.body.tree(),
            hull: self.entry.body.hull(),
            p,
            q: self.facing,
        };
        let time = self.cache.map_or(time, |cache| {
            ScanTime::Frame(cache, matches!(time, ScanTime::Target))
        });
        let hits = self
            .physics
            .scan(self.terrain, shape, d, &self.filter, time, |hit| {
                if Some(hit.id.as_str()) == ignore {
                    return false;
                }
                if d == V::ZERO {
                    return hit.penetration > 0.00001;
                }
                hit.fraction > 0. || d.dot(vec(hit.normal)) < -1e-9
            })?;
        Ok(hits.into_iter().next())
    }
    fn walkable(&self, h: &Hit) -> bool {
        f64::from(h.normal[1]) + 1e-6 >= self.floor_y
    }
    fn probe(&self, p: V, depth: f64, time: ScanTime) -> Result<Option<Hit>> {
        self.first(p, -V::Y * depth, time, None)
    }
    fn carry(&self, p: V, ground: &Hit) -> Result<(V, Option<Hit>)> {
        let Some(e) = self.physics.0.bodies.get(&ground.id) else {
            return Ok((p, None));
        };
        if e.body.kind != BodyKind::Kinematic {
            return Ok((p, None));
        }
        let now = Collider::from_entry(e);
        let end = ScanTime::Target.collider(e);
        let destination = end.p + end.q * (now.q.conjugate() * (p - now.p));
        let mut delta = destination - p;
        if let Some(plane) = self.physics.config().plane {
            delta = plane.project(delta);
        }
        if delta.length_squared() < 1e-14 {
            return Ok((p, None));
        }
        let hit = self.first(p, delta, ScanTime::Target, Some(&ground.id))?;
        Ok((travel(p, delta, hit.as_ref()), hit))
    }
    /// A valid step needs headroom, clear forward travel, then a walkable
    /// landing within budget. A rounded foot can reach the riser a radius
    /// before its centre reaches the tread, so inspect the tread separately.
    fn stair(&self, p: V, d: V) -> Result<Option<(V, Hit)>> {
        let height = f64::from(self.request.step_height);
        let forward = dvec3(d.x, 0., d.z);
        if height <= SKIN || forward.length_squared() < 1e-14 {
            return Ok(None);
        }
        let lift = V::Y * (height + 2. * SKIN);
        if self.first(p, lift, ScanTime::Target, None)?.is_some() {
            return Ok(None);
        }
        let raised = p + lift;
        if self
            .first(raised, forward, ScanTime::Target, None)?
            .is_some()
        {
            return Ok(None);
        }
        let down = height + f64::from(self.request.snap_distance) + 4. * SKIN;
        let Some(hit) = self.probe(raised + forward, down, ScanTime::Target)? else {
            return Ok(None);
        };
        let end = travel(raised + forward, -V::Y * down, Some(&hit));
        let rise = end.y - p.y;
        if rise < SKIN || rise > height + 3. * SKIN {
            return Ok(None);
        }
        if self.walkable(&hit) {
            return Ok(Some((end, hit)));
        }
        let reach = match self.entry.body.shape {
            Shape::Sphere { radius } | Shape::Capsule { radius, .. } => f64::from(radius),
            _ => 0.,
        };
        if reach == 0. || hit.normal[1] <= 0. {
            return Ok(None);
        }
        let extra = forward.normalize() * reach;
        if self
            .first(raised + forward, extra, ScanTime::Target, None)?
            .is_some()
        {
            return Ok(None);
        }
        if let Some(tread) = self.probe(raised + forward + extra, down, ScanTime::Target)?
            && tread.id == hit.id
            && self.walkable(&tread)
        {
            return Ok(Some((end, tread)));
        }
        Ok(None)
    }
    /// The trailing rounded edge of a short step can contact the foot
    /// before the lower floor does. Keep the real edge contact only while
    /// moving off that same support toward a verified walkable landing.
    /// An isolated cliff and the face of an uphill ramp both fail this test.
    fn descent(&self, p: V, edge: &Hit, prior: Option<&Hit>, snap: f64) -> Result<bool> {
        if edge.normal[1] <= 0.
            || self.request.step_height == 0.
            || prior.is_none_or(|h| h.id != edge.id)
        {
            return Ok(false);
        }
        let reach = match self.entry.body.shape {
            Shape::Sphere { radius } | Shape::Capsule { radius, .. } => f64::from(radius),
            _ => return Ok(false),
        };
        let mut forward = vec(self.request.displacement);
        forward.y = 0.;
        if forward.dot(vec(edge.normal)) <= 1e-9 {
            return Ok(false);
        }
        let ahead = forward.normalize() * reach;
        if self.first(p, ahead, ScanTime::Target, None)?.is_some() {
            return Ok(false);
        }
        let down = snap.min(f64::from(self.request.step_height) + 4. * SKIN);
        let landing = self.probe(p + ahead, down, ScanTime::Target)?;
        Ok(landing.is_some_and(|h| self.walkable(&h) && h.distance + 0.0005 >= edge.distance))
    }
    fn plan(&self) -> Result<Movement> {
        let start = vec(self.entry.pose.translation);
        let mut p = start;
        let mut remaining = vec(self.request.displacement);
        let snap = f64::from(self.request.snap_distance) + 3. * SKIN;
        let top_down = self.physics.config().plane == Some(Plane::Xz);
        let floor = if top_down {
            None
        } else {
            self.probe(p, snap, ScanTime::Current)?
        };
        let prior = self.entry.pose.movement.as_ref();
        let standing = floor.as_ref().is_some_and(|h| {
            self.walkable(h)
                || prior.is_some_and(|m| m.stepped && m.support.as_deref() == Some(h.id.as_str()))
        });
        let mut hits = vec![];
        let mut blocked = false;
        let mut step = None;
        if standing
            && self.request.carry
            && let Some(h) = floor.as_ref()
        {
            let (moved, barrier) = self.carry(p, h)?;
            p = moved;
            if let Some(hit) = barrier {
                hits.push(hit);
                blocked = true;
            }
        }
        for _ in 0..4 {
            let Some(h) = self.first(p, V::ZERO, ScanTime::Target, None)? else {
                break;
            };
            p += vec(h.normal) * (f64::from(h.penetration) + SKIN);
            hits.push(h);
        }
        let allow_snap = standing && remaining.y <= 0.;
        let mut planes = Vec::<V>::new();
        let mut lifted = false;
        for _ in 0..self.request.max_slides {
            if remaining.length_squared() < 1e-14 {
                break;
            }
            let Some(h) = self.first(p, remaining, ScanTime::Target, None)? else {
                p += remaining;
                remaining = V::ZERO;
                break;
            };
            let next = travel(p, remaining, Some(&h));
            remaining -= next - p;
            p = next;
            let walkable = self.walkable(&h);
            let mut n = vec(h.normal).normalize();
            // A height field can curve into the tangent within a few microns.
            // At grazing incidence subtracting the skin along the travel vector
            // leaves zero usable separation. Give the remaining slide vertical
            // clearance once, cast for headroom and snap back to support below.
            if allow_snap
                && !lifted
                && walkable
                && h.id == GROUND_ID
                && remaining.x * remaining.x + remaining.z * remaining.z > 1e-12
            {
                let lift = V::Y * (2. * SKIN);
                let ceiling = self.first(p, lift, ScanTime::Target, Some(GROUND_ID))?;
                p = travel(p, lift, ceiling.as_ref());
                lifted = true;
            }
            hits.push(h);
            if !walkable
                && allow_snap
                && n.y > -1e-6
                && let Some((landing, ground)) = self.stair(p, remaining)?
            {
                p = landing;
                step = Some(ground);
                remaining = V::ZERO;
                break;
            }
            if !walkable {
                blocked = true;
                // Project onto the horizontal obstruction, otherwise pushing
                // continuously into a steep slope would let a character climb.
                if n.y > 0. {
                    n.y = 0.;
                    n = n.normalize_or_zero();
                }
            }
            if n == V::ZERO {
                break;
            }
            remaining -= n * n.dot(remaining).min(0.);
            for &old in &planes {
                if old.dot(remaining) < -1e-9 {
                    let crease = old.cross(n).normalize_or_zero();
                    remaining = crease * crease.dot(remaining);
                }
            }
            planes.push(n);
        }
        if remaining.length_squared() > 1e-10 {
            blocked = true;
        }
        let mut stepped = step.is_some();
        let mut ground = step;
        if !top_down && ground.is_none() && self.request.displacement[1] <= 0. {
            let depth = if allow_snap { snap } else { 3. * SKIN };
            if let Some(h) = self.probe(p, depth, ScanTime::Target)? {
                let walkable = self.walkable(&h);
                stepped = !walkable && allow_snap && self.descent(p, &h, floor.as_ref(), depth)?;
                if walkable || stepped {
                    p = travel(p, -V::Y * depth, Some(&h));
                    ground = Some(h);
                }
            }
        }
        let support = ground.as_ref().map(|h| h.id.clone());
        let normal = ground.as_ref().map_or([0.; 3], |h| h.normal);
        if let Some(h) = ground {
            hits.push(h);
        }
        let result = Movement {
            translation: arr(p),
            displacement: arr(p - start),
            grounded: support.is_some(),
            support,
            normal,
            stepped,
            blocked,
            hits,
        };
        result.validate()?;
        Ok(result)
    }
}

fn travel(p: V, d: V, hit: Option<&Hit>) -> V {
    match hit {
        Some(h) => p + d.normalize_or_zero() * (f64::from(h.distance) - SKIN).max(0.),
        None => p + d,
    }
}

impl Physics {
    /// Preview one tick of locomotion without modifying a body. The same move
    /// sent via BodyAction::MoveAndSlide is resolved after all platform targets.
    pub fn move_and_slide(
        &self,
        terrain: &Terrain,
        id: &str,
        request: &CharacterMove,
    ) -> Result<Movement> {
        self.move_with_cache(terrain, id, request, None)
    }
    pub(crate) fn move_with_cache(
        &self,
        terrain: &Terrain,
        id: &str,
        request: &CharacterMove,
        cache: Option<&FrameQueries>,
    ) -> Result<Movement> {
        request.validate()?;
        if let Some(plane) = self.config().plane {
            plane.linear(request.displacement)?;
        }
        let e = self
            .0
            .bodies
            .get(id)
            .ok_or_else(|| format!("Unknown body {id}"))?;
        if e.body.kind != BodyKind::Kinematic || e.body.sensor || !e.pose.enabled {
            return Err("Character movement needs an enabled, solid kinematic body".into());
        }
        let filter = QueryFilter {
            layer: e.body.layer,
            mask: e.body.mask,
            ignore: Some(id.into()),
            sensors: false,
            terrain: e.body.terrain,
            limit: 1,
        };
        Controller {
            physics: self,
            cache,
            entry: e,
            facing: quat(e.target.map_or(e.pose.rotation, |(_, r)| r)),
            terrain,
            request,
            filter,
            floor_y: glam::DVec2::from_angle(f64::from(request.max_slope_degrees).to_radians()).x,
        }
        .plan()
    }
    pub(super) fn moves(&self, terrain: &Terrain) -> Result<BTreeMap<String, Movement>> {
        let cache = FrameQueries::default();
        self.0
            .bodies
            .iter()
            .filter_map(|(id, e)| {
                let request = e.controller.as_ref()?;
                if !e.pose.enabled {
                    return None;
                }
                Some(
                    self.move_with_cache(terrain, id, request, Some(&cache))
                        .map(|m| (id.clone(), m)),
                )
            })
            .collect()
    }
}
