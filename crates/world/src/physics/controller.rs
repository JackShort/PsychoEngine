//! Kinematic locomotion. The exact same procedure serves a preview query and a
//! queued BodyAction, so a navigation planner can exercise the real controller.
use super::geometry::Collider;
use super::query::{FrameTree, ScanTime};
use super::*;

const SKIN: f64 = 0.00012;
const MAX_HITS: usize = 16;
const MOVE_PARALLEL_THRESHOLD: usize = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct CharacterMove {
    /// Requested displacement for this tick, including jumps. In world space by
    /// default, or in the active reference frame's local basis when `localSpace` is true.
    pub displacement: [f32; 3],
    pub step_height: f32,
    pub snap_distance: f32,
    pub max_slope_degrees: f32,
    pub carry: bool,
    /// Rotate the character's facing with its moving support or reference frame.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carry_rotation: bool,
    /// Interpret `displacement` in the active `Body.frame` local coordinate basis.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_space: bool,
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
            carry_rotation: false,
            local_space: false,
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
    fn floor_normal(&self) -> f64 {
        glam::DVec2::from_angle(f64::from(self.max_slope_degrees).to_radians()).x
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Movement {
    pub translation: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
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
            || self.rotation.is_some_and(|r| !valid_rotation(r))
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

struct FrameStep {
    now_p: V,
    now_q: Q,
    end_p: V,
    end_q: Q,
}

#[derive(Clone, Copy)]
enum MoveIndex<'a> {
    None,
    Frame(&'a FrameQueries),
    Shared(&'a FrameTree),
    Still(&'a QueryIndex<'a>),
}

/// What became of one attempt to step up.
enum Rise {
    /// Something stops the rise or the travel at its top.
    NoRoom,
    /// The way is free, but nothing there to stand on within the budget.
    NoTread,
    Landed(V, Hit),
}

struct Controller<'a> {
    physics: &'a Physics,
    cache: MoveIndex<'a>,
    entry: &'a Entry,
    facing: Q,
    up: V,
    frame: Option<FrameStep>,
    terrain: &'a Terrain,
    request: &'a CharacterMove,
    filter: QueryFilter,
    floor_y: f64,
}
impl<'a> Controller<'a> {
    fn first_with(
        &self,
        p: V,
        q: Q,
        d: V,
        time: ScanTime,
        ignore: Option<&str>,
    ) -> Result<Option<Hit>> {
        self.cast(self.collider(p, q), d, time, ignore)
    }
    fn collider(&self, p: V, q: Q) -> Collider<'_> {
        Collider {
            shape: &self.entry.body.shape,
            tree: self.entry.body.tree(),
            hull: self.entry.body.hull(),
            p,
            q,
        }
    }
    fn cast(
        &self,
        shape: Collider<'_>,
        d: V,
        time: ScanTime,
        ignore: Option<&str>,
    ) -> Result<Option<Hit>> {
        let target = matches!(time, ScanTime::Target);
        let time = match self.cache {
            MoveIndex::None => time,
            MoveIndex::Frame(cache) => ScanTime::Frame(cache, target),
            MoveIndex::Shared(tree) => ScanTime::SharedTree(tree, target),
            MoveIndex::Still(index) => ScanTime::Indexed(index),
        };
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
        vec(h.normal).dot(self.up) + 1e-6 >= self.floor_y
    }
    fn probe_with(&self, p: V, q: Q, up: V, depth: f64, time: ScanTime) -> Result<Option<Hit>> {
        self.first_with(p, q, -up * depth, time, None)
    }
    fn carry(&self, p: V, ground: &Hit) -> Result<(V, Q, Option<Hit>)> {
        let Some(e) = self.physics.0.bodies.get(&ground.id) else {
            return Ok((p, self.facing, None));
        };
        if e.body.kind != BodyKind::Kinematic {
            return Ok((p, self.facing, None));
        }
        let now = Collider::from_entry(e);
        let end = ScanTime::Target.collider(e);
        let dq = (end.q * now.q.conjugate()).normalize();
        let next_q = if self.request.carry_rotation {
            (dq * self.facing).normalize()
        } else {
            self.facing
        };
        let destination = end.p + dq * (p - now.p);
        let mut delta = destination - p;
        if let Some(plane) = self.physics.config().plane {
            delta = plane.project(delta);
        }
        if delta.length_squared() < 1e-14 {
            return Ok((p, next_q, None));
        }
        let hit = self.first_with(p, next_q, delta, ScanTime::Target, Some(&ground.id))?;
        Ok((travel(p, delta, hit.as_ref()), next_q, hit))
    }
    /// Rise by the whole `stepHeight` if there is room. If something overhead
    /// stops that rise or the travel at its top, rise only to the tread. There
    /// the way must be free for a foot's radius more, past the edge that a
    /// rounded foot meets first. Nobody climbs an edge without room to stand
    /// behind it.
    fn stair(&self, p: V, q: Q, d: V) -> Result<Option<(V, Hit)>> {
        let height = f64::from(self.request.step_height);
        let forward = d - self.up * d.dot(self.up);
        if height <= SKIN || forward.length_squared() < 1e-14 {
            return Ok(None);
        }
        match self.rise(p, q, forward, forward, height)? {
            Rise::Landed(end, hit) => return Ok(Some((end, hit))),
            Rise::NoTread => return Ok(None),
            Rise::NoRoom => {}
        }
        let ahead = forward + forward.normalize() * self.reach();
        if let Some(tread) = self.tread(p + ahead, q, height)?
            && let Rise::Landed(end, hit) = self.rise(p, q, forward, ahead, tread)?
        {
            return Ok(Some((end, hit)));
        }
        Ok(None)
    }
    /// Radius of a rounded foot.
    fn reach(&self) -> f64 {
        match self.entry.body.shape {
            Shape::Sphere { radius } | Shape::Capsule { radius, .. } => f64::from(radius),
            _ => 0.,
        }
    }
    /// How far the character would have to rise to stand at `p`, if less than
    /// `height`. A capsule asks with its foot alone. Its head may not fit
    /// under the ceiling at the height this looks down from.
    fn tread(&self, p: V, q: Q, height: f64) -> Result<Option<f64>> {
        let top = height + 2. * SKIN;
        let mut foot = self.collider(p + self.up * top, q);
        let sphere;
        if let Shape::Capsule { radius, half_height } = *foot.shape {
            sphere = Shape::Sphere { radius };
            foot.shape = &sphere;
            foot.p -= q * V::Y * f64::from(half_height);
        }
        let hit = self.cast(foot, -self.up * top, ScanTime::Target, None)?;
        Ok(hit
            .map(|h| top - (f64::from(h.distance) - SKIN).max(0.))
            .filter(|rise| (SKIN..height).contains(rise)))
    }
    /// A valid step needs headroom, clear forward travel, then a walkable
    /// landing within budget. A rounded foot can reach the riser a radius
    /// before its centre reaches the tread, so inspect the tread separately.
    /// `free` is how far the way must be clear at the top.
    fn rise(&self, p: V, q: Q, forward: V, free: V, height: f64) -> Result<Rise> {
        let lift = self.up * (height + 2. * SKIN);
        if self.first_with(p, q, lift, ScanTime::Target, None)?.is_some() {
            return Ok(Rise::NoRoom);
        }
        let raised = p + lift;
        if self
            .first_with(raised, q, free, ScanTime::Target, None)?
            .is_some()
        {
            return Ok(Rise::NoRoom);
        }
        let down = height + f64::from(self.request.snap_distance) + 4. * SKIN;
        let Some(hit) = self.probe_with(raised + forward, q, self.up, down, ScanTime::Target)? else {
            return Ok(Rise::NoTread);
        };
        let end = travel(raised + forward, -self.up * down, Some(&hit));
        let rise = (end - p).dot(self.up);
        if rise < SKIN || rise > height + 3. * SKIN {
            return Ok(Rise::NoTread);
        }
        if self.walkable(&hit) {
            return Ok(Rise::Landed(end, hit));
        }
        let reach = self.reach();
        if reach == 0. || vec(hit.normal).dot(self.up) <= 0. {
            return Ok(Rise::NoTread);
        }
        let extra = forward.normalize() * reach;
        if self
            .first_with(raised + forward, q, extra, ScanTime::Target, None)?
            .is_some()
        {
            return Ok(Rise::NoRoom);
        }
        if let Some(tread) =
            self.probe_with(raised + forward + extra, q, self.up, down, ScanTime::Target)?
            && tread.id == hit.id
            && self.walkable(&tread)
        {
            return Ok(Rise::Landed(end, tread));
        }
        Ok(Rise::NoTread)
    }
    /// The trailing rounded edge of a short step can contact the foot
    /// before the lower floor does. Keep the real edge contact only while
    /// moving off that same support toward a verified walkable landing.
    /// An isolated cliff and the face of an uphill ramp both fail this test.
    fn descent(
        &self,
        p: V,
        q: Q,
        requested: V,
        edge: &Hit,
        prior: Option<&Hit>,
        snap: f64,
    ) -> Result<bool> {
        if vec(edge.normal).dot(self.up) <= 0.
            || self.request.step_height == 0.
            || prior.is_none_or(|h| h.id != edge.id)
        {
            return Ok(false);
        }
        let reach = match self.entry.body.shape {
            Shape::Sphere { radius } | Shape::Capsule { radius, .. } => f64::from(radius),
            _ => return Ok(false),
        };
        let forward = requested - self.up * requested.dot(self.up);
        if forward.dot(vec(edge.normal)) <= 1e-9 {
            return Ok(false);
        }
        let ahead = forward.normalize() * reach;
        if self.first_with(p, q, ahead, ScanTime::Target, None)?.is_some() {
            return Ok(false);
        }
        let down = snap.min(f64::from(self.request.step_height) + 4. * SKIN);
        let landing = self.probe_with(p + ahead, q, self.up, down, ScanTime::Target)?;
        Ok(landing.is_some_and(|h| self.walkable(&h) && h.distance + 0.0005 >= edge.distance))
    }
    fn plan(&self) -> Result<Movement> {
        let start = vec(self.entry.pose.translation);
        let mut p = start;
        let mut facing = self.facing;
        let mut rotated = false;
        let requested = if self.request.local_space
            && let Some(fr) = &self.frame
        {
            fr.end_q * vec(self.request.displacement)
        } else {
            vec(self.request.displacement)
        };
        // One that falls by its script stays at the edge of the world, too.
        let requested = if solver::leaves(start, requested) { V::ZERO } else { requested };
        let mut remaining = requested;
        let snap = f64::from(self.request.snap_distance) + 3. * SKIN;
        let top_down = self.physics.config().plane == Some(Plane::Xz);
        let start_up = self
            .frame
            .as_ref()
            .map_or(V::Y, |fr| (fr.now_q * V::Y).normalize());
        let floor = if top_down {
            None
        } else {
            self.probe_with(p, facing, start_up, snap, ScanTime::Current)?
        };
        let prior = self.entry.pose.movement.as_ref();
        let standing = floor.as_ref().is_some_and(|h| {
            vec(h.normal).dot(start_up) + 1e-6 >= self.floor_y
                || prior.is_some_and(|m| m.stepped && m.support.as_deref() == Some(h.id.as_str()))
        });
        let mut hits = vec![];
        let mut blocked = false;
        let mut step = None;
        if let Some(fr) = &self.frame {
            let dq = (fr.end_q * fr.now_q.conjugate()).normalize();
            let carried_p = fr.end_p + dq * (p - fr.now_p);
            let mut delta = carried_p - p;
            if let Some(plane) = self.physics.config().plane {
                delta = plane.project(delta);
            }
            p += delta;
            #[cfg(not(fault = "frame_skip_rotation_carry"))]
            {
                let next_q = (dq * facing).normalize();
                if next_q.dot(facing).abs() < 1. - 1e-12 {
                    facing = next_q;
                    rotated = true;
                }
            }
        } else if standing
            && self.request.carry
            && let Some(h) = floor.as_ref()
        {
            let (moved, next_q, barrier) = self.carry(p, h)?;
            p = moved;
            if next_q.dot(facing).abs() < 1. - 1e-12 {
                facing = next_q;
                rotated = true;
            }
            if let Some(hit) = barrier {
                hits.push(hit);
                blocked = true;
            }
        }
        for _ in 0..4 {
            let Some(h) = self.first_with(p, facing, V::ZERO, ScanTime::Target, None)? else {
                break;
            };
            p += vec(h.normal) * (f64::from(h.penetration) + SKIN);
            hits.push(h);
        }
        let allow_snap = standing && remaining.dot(self.up) <= 0.;
        let mut planes = Vec::<V>::new();
        let mut lifted = false;
        for _ in 0..self.request.max_slides {
            if remaining.length_squared() < 1e-14 {
                break;
            }
            let Some(h) = self.first_with(p, facing, remaining, ScanTime::Target, None)? else {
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
                && (remaining - self.up * remaining.dot(self.up)).length_squared() > 1e-12
            {
                let lift = self.up * (2. * SKIN);
                let ceiling =
                    self.first_with(p, facing, lift, ScanTime::Target, Some(GROUND_ID))?;
                p = travel(p, lift, ceiling.as_ref());
                lifted = true;
            }
            hits.push(h);
            if !walkable
                && allow_snap
                && n.dot(self.up) > -1e-6
                && let Some((landing, ground)) = self.stair(p, facing, remaining)?
            {
                p = landing;
                step = Some(ground);
                remaining = V::ZERO;
                break;
            }
            if !walkable {
                blocked = true;
                // Remove uphill drive before projecting onto a steep face.
                // While falling, keep the real contact plane for the slide:
                // a vertical wall approximation leaves gravity pointing into
                // the same rounded edge on every sweep, even on the way out.
                let ny = n.dot(self.up);
                if ny > 0. {
                    let wall = (n - self.up * ny).normalize_or_zero();
                    if remaining.dot(self.up) < 0. {
                        remaining -= wall * wall.dot(remaining).min(0.);
                    } else {
                        n = wall;
                    }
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
        if !top_down && ground.is_none() && requested.dot(self.up) <= 0. {
            let depth = if allow_snap { snap } else { 3. * SKIN };
            if let Some(h) = self.probe_with(p, facing, self.up, depth, ScanTime::Target)? {
                let walkable = self.walkable(&h);
                stepped = !walkable
                    && allow_snap
                    && self.descent(p, facing, requested, &h, floor.as_ref(), depth)?;
                if walkable || stepped {
                    p = travel(p, -self.up * depth, Some(&h));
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
            rotation: rotated.then(|| facing.to_array().map(|x| zero(x as f32))),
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
        let index = cache.map_or(MoveIndex::None, MoveIndex::Frame);
        self.move_with_index(terrain, id, request, index)
    }
    fn move_with_index(
        &self,
        terrain: &Terrain,
        id: &str,
        request: &CharacterMove,
        cache: MoveIndex<'_>,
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
            hit_regions: false,
            subtick: None,
        };
        let frame = e
            .pose
            .frame
            .as_deref()
            .and_then(|fid| self.0.bodies.get(fid))
            .filter(|fe| fe.pose.enabled)
            .map(|fe| {
                let now = Collider::from_entry(fe);
                let end = ScanTime::Target.collider(fe);
                FrameStep {
                    now_p: now.p,
                    now_q: now.q,
                    end_p: end.p,
                    end_q: end.q,
                }
            });
        let up = frame
            .as_ref()
            .map_or(V::Y, |fr| (fr.end_q * V::Y).normalize());
        Controller {
            physics: self,
            cache,
            entry: e,
            facing: quat(e.target.map_or(e.pose.rotation, |(_, r)| r)),
            up,
            frame,
            terrain,
            request,
            filter,
            floor_y: request.floor_normal(),
        }
        .plan()
    }
    /// Read-only character-controller prediction step against static bodies (or
    /// all bodies when `static_only` is false) and terrain. Used by client-side
    /// prediction in Server-Projected multiplayer without mutating simulation state.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_character_step(
        &self,
        terrain: &Terrain,
        body: &Body,
        translation: [f32; 3],
        rotation: [f32; 4],
        request: &CharacterMove,
        ignore: Option<&str>,
        static_only: bool,
    ) -> Result<Movement> {
        request.validate()?;
        check_transform(translation, rotation)?;
        let mut transient = body.clone();
        transient.kind = BodyKind::Kinematic;
        transient.sensor = false;
        let mut alone = Physics::with_body_limit(self.config().clone(), 1)?;
        alone.insert("walker", &transient, translation, rotation)?;
        let entry = alone.0.bodies.remove("walker").unwrap();
        let index = self.query_index_where(|id, body, _| {
            ignore != Some(id) && (!static_only || body.kind == BodyKind::Static)
        });
        Controller {
            physics: self,
            cache: MoveIndex::Still(&index),
            entry: &entry,
            facing: quat(rotation),
            up: V::Y,
            frame: None,
            terrain,
            request,
            filter: QueryFilter {
                layer: entry.body.layer,
                mask: entry.body.mask,
                terrain: entry.body.terrain,
                ignore: ignore.map(str::to_string),
                limit: 1,
                ..Default::default()
            },
            floor_y: request.floor_normal(),
        }
        .plan()
    }
    /// Where the characters among `entries` go in this tick.
    pub(super) fn moves(&self, terrain: &Terrain, entries: &[(&String, &Entry)]) -> Result<BTreeMap<String, Movement>> {
        let movers: Vec<(&String, &CharacterMove)> = entries
            .iter()
            .filter_map(|&(id, e)| {
                let request = e.controller.as_ref()?;
                e.pose.enabled.then_some((id, request))
            })
            .collect();
        if movers.is_empty() {
            return Ok(BTreeMap::new());
        }
        if movers.len() >= MOVE_PARALLEL_THRESHOLD && crate::parallel::configured_threads() > 1 {
            let tree = (self.len() >= 32).then(|| FrameTree::build(self));
            let tree_ref = tree.as_ref();
            let solved = crate::parallel::par_try_map_indexed(
                &movers,
                MOVE_PARALLEL_THRESHOLD,
                |_, &(id, request)| {
                    let index = tree_ref.map_or(MoveIndex::None, MoveIndex::Shared);
                    self.move_with_index(terrain, id, request, index)
                },
            )?;
            let mut out = BTreeMap::new();
            for ((id, _), movement) in movers.into_iter().zip(solved) {
                out.insert(id.clone(), movement);
            }
            return Ok(out);
        }
        let cache = FrameQueries::default();
        movers
            .into_iter()
            .map(|(id, request)| {
                self.move_with_cache(terrain, id, request, Some(&cache))
                    .map(|m| (id.clone(), m))
            })
            .collect()
    }
}

impl QueryIndex<'_> {
    /// Whether a kinematic body that isn't in the world can walk straight from
    /// one point to another, `stride` metres a tick, among the bodies of this
    /// index, held still. It passes through the body `ignore`.
    ///
    /// The points say where floors are. A rounded foot closer than its radius
    /// to a step can't stand on one, so the walk starts in front of a step
    /// that lies ahead, and otherwise on its edge. It may also end in front of
    /// the step when the body doesn't get onto it.
    pub fn walk(
        &self,
        terrain: &Terrain,
        body: &Body,
        [from, to]: [[f32; 3]; 2],
        stride: f32,
        request: &CharacterMove,
        ignore: Option<&str>,
    ) -> Result<bool> {
        let foot = match body.shape {
            Shape::Capsule { radius, .. } => f64::from(radius),
            _ => 0.,
        };
        let toward = (vec(to) - vec(from)).with_y(0.).normalize_or_zero();
        let mut alone = Physics::default();
        alone.insert("walker", body, from, IDENTITY)?;
        let mut entry = alone.0.bodies.remove("walker").unwrap();
        let mut request = request.clone();
        let depth = f64::from(request.snap_distance) + 3. * SKIN;
        let start = self.controller(terrain, &entry, &request, ignore);
        let mut p = vec(from);
        if let Some(rise) = start.tread(p, Q::IDENTITY, f64::from(request.step_height))? {
            let back = p - toward * foot;
            let front = if start.first_with(back, Q::IDENTITY, V::ZERO, ScanTime::Current, None)?.is_none() {
                let hit = start.first_with(back, Q::IDENTITY, toward * foot, ScanTime::Current, None)?;
                hit.map(|hit| travel(back, toward * foot, Some(&hit)))
            } else {
                None
            };
            p = front.unwrap_or(p + V::Y * rise);
        }
        let Some(ground) = start.probe_with(p, Q::IDENTITY, V::Y, depth, ScanTime::Current)? else {
            return Ok(false);
        };
        if start.first_with(p, Q::IDENTITY, V::ZERO, ScanTime::Current, Some(&ground.id))?.is_some() {
            return Ok(false);
        }
        entry.pose.translation = arr(p);
        entry.pose.movement = Some(Movement {
            translation: arr(p),
            rotation: None,
            displacement: [0.; 3],
            grounded: true,
            support: Some(ground.id),
            normal: ground.normal,
            stepped: true,
            blocked: false,
            hits: vec![],
        });
        let mut idle = 0;
        loop {
            let at = entry.pose.translation;
            // It steers for the goal like a follower, since a slope can turn it
            // aside. A drop off an edge can take it past the goal.
            let left = vec(to) - vec(at);
            let ahead = left.dot(toward);
            let aside = (left - toward * ahead).with_y(0.).length();
            let level = left.with_y(0.);
            let distance = level.length();
            if distance < 0.001 || ahead <= 0. && aside < 0.05 {
                return Ok(left.y.abs() < f64::from(request.step_height) + 0.01);
            }
            if idle > 3 {
                return Ok(distance < foot && left.y.abs() < 0.02);
            }
            // Off an edge without support, a follower drops to the floor below.
            let grounded = entry.pose.movement.as_ref().is_some_and(|m| m.grounded);
            let step = distance.min(f64::from(stride));
            request.displacement = arr(if grounded {
                level * (step / distance)
            } else {
                V::NEG_Y * f64::from(request.step_height)
            });
            let moved = self.controller(terrain, &entry, &request, ignore).plan()?;
            if distance - (vec(to) - vec(moved.translation)).with_y(0.).length() < 0.5 * step {
                idle += 1;
            }
            entry.pose.translation = moved.translation;
            entry.pose.movement = Some(moved);
        }
    }
    fn controller<'a>(
        &'a self,
        terrain: &'a Terrain,
        entry: &'a Entry,
        request: &'a CharacterMove,
        ignore: Option<&str>,
    ) -> Controller<'a> {
        Controller {
            physics: self.physics,
            cache: MoveIndex::Still(self),
            entry,
            facing: Q::IDENTITY,
            up: V::Y,
            frame: None,
            terrain,
            request,
            filter: QueryFilter {
                layer: entry.body.layer,
                mask: entry.body.mask,
                terrain: entry.body.terrain,
                ignore: ignore.map(str::to_string),
                limit: 1,
                ..Default::default()
            },
            floor_y: request.floor_normal(),
        }
    }
}

#[cfg(test)]
mod predict_tests {
    use super::*;

    fn capsule_body() -> Body {
        Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule {
                radius: 0.35,
                half_height: 0.55,
            },
            ..Default::default()
        }
    }

    #[test]
    fn predict_character_step_blocks_on_static_wall_slides_and_steps_up() {
        let mut physics = Physics::default();
        // Flat floor at y = 0 (top face at y = 0).
        physics
            .insert(
                "floor",
                &Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box {
                        half_extents: [20.0, 0.5, 20.0],
                    },
                    ..Default::default()
                },
                [0.0, -0.5, 0.0],
                IDENTITY,
            )
            .unwrap();
        // Tall static wall at x = 1.0 (faces x = 0.5..1.5, y = 0..4).
        physics
            .insert(
                "wall",
                &Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box {
                        half_extents: [0.5, 2.0, 4.0],
                    },
                    ..Default::default()
                },
                [1.0, 2.0, 0.0],
                IDENTITY,
            )
            .unwrap();
        // Low static stair step at z = -1.5 (height 0.20 m <= step_height 0.30 m).
        physics
            .insert(
                "stair",
                &Body {
                    kind: BodyKind::Static,
                    shape: Shape::Box {
                        half_extents: [2.0, 0.10, 0.5],
                    },
                    ..Default::default()
                },
                [-2.0, 0.10, -1.5],
                IDENTITY,
            )
            .unwrap();
        // Dynamic crate in the middle; ignored when static_only = true.
        physics
            .insert(
                "crate",
                &Body {
                    kind: BodyKind::Dynamic,
                    shape: Shape::Box {
                        half_extents: [0.4, 0.4, 0.4],
                    },
                    ..Default::default()
                },
                [-1.0, 0.4, 0.0],
                IDENTITY,
            )
            .unwrap();

        let terrain = Terrain::default();
        let player = capsule_body();
        let before_count = physics.len();

        // 1. Diagonal move into wall at x = 0.5 (capsule center starts at x = 0.0, y = 0.90).
        // Must block along X (stopping near x = 0.15 = 0.5 - 0.35 radius) while sliding along Z!
        let wall_move = physics
            .predict_character_step(
                &terrain,
                &player,
                [0.0, 0.90, 0.0],
                IDENTITY,
                &CharacterMove {
                    displacement: [0.4, 0.0, 0.3],
                    ..Default::default()
                },
                None,
                true,
            )
            .unwrap();
        assert!(wall_move.blocked, "static wall must block penetration");
        assert!(wall_move.translation[0] <= 0.16, "stopped before wall: {:?}", wall_move.translation);
        assert!(wall_move.translation[2] > 0.25, "must slide tangentially along wall: {:?}", wall_move.translation);
        assert!(wall_move.grounded);

        // 2. Move onto low 0.20 m stair step must step up cleanly.
        let step_move = physics
            .predict_character_step(
                &terrain,
                &player,
                [-2.0, 0.90, -0.6],
                IDENTITY,
                &CharacterMove {
                    displacement: [0.0, 0.0, -0.5],
                    step_height: 0.30,
                    ..Default::default()
                },
                None,
                true,
            )
            .unwrap();
        assert!(step_move.grounded);
        assert!(step_move.stepped, "low stair must trigger step-up: {step_move:?}");
        assert!(step_move.translation[1] > 1.05, "elevated onto stair: {:?}", step_move.translation);

        // 3. static_only = true ignores dynamic crate; static_only = false collides with it.
        let ignore_dyn = physics
            .predict_character_step(
                &terrain,
                &player,
                [-0.2, 0.90, 0.0],
                IDENTITY,
                &CharacterMove {
                    displacement: [-0.8, 0.0, 0.0],
                    ..Default::default()
                },
                None,
                true,
            )
            .unwrap();
        assert!(!ignore_dyn.blocked);
        let hit_dyn = physics
            .predict_character_step(
                &terrain,
                &player,
                [-0.2, 0.90, 0.0],
                IDENTITY,
                &CharacterMove {
                    displacement: [-0.8, 0.0, 0.0],
                    ..Default::default()
                },
                None,
                false,
            )
            .unwrap();
        assert!(hit_dyn.blocked);

        // Read-only invariant: Physics body map is untouched.
        assert_eq!(physics.len(), before_count);
    }
}
