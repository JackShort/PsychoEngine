//! One held movement intent. Plans resumably and follows floor spans with
//! one MoveAndSlide per simulation tick. No path may teleport a character.
use super::*;
use live::{Block, View};
use search::{Outcome, Search};
mod coarse;
mod stream;

fn speed() -> f32 {
    3.
}
fn acceptance() -> f32 {
    0.04
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Goal {
    #[serde(default = "search::profile")]
    pub profile: String,
    pub to: Point,
    #[serde(default = "speed")]
    pub speed: f32,
    #[serde(default = "acceptance")]
    pub acceptance: f32,
    /// In a streamed world, the cell whose frame `to` is given in. The
    /// destination may lie many cells beyond the live region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<[i32; 3]>,
}
impl Goal {
    fn validate(&self) -> Result<()> {
        if !valid_id(&self.profile)
            || !finite(self.to)
            || !(0.02..=18.).contains(&self.speed)
            || !(0.002..=1.).contains(&self.acceptance)
        {
            return Err("navigate needs a named profile, destination foot position, speed 0.02–18 m/s and acceptance 0.002–1 m".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Phase {
    #[default]
    Ground,
    Board,
    Ride,
    Depart,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Track {
    status: String,
    phase: Phase,
    link: Option<String>,
    next: Option<Point>,
    navigation_revision: String,
    blocked: Option<Block>,
    invalidated: Option<Block>,
    expansions: usize,
    total_expansions: usize,
    plans: u32,
    invalidations: u32,
    index: usize,
    points: usize,
    stuck: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Agent {
    goal: Goal,
    track: Track,
    route: Option<Ticket>,
    search: Option<Search>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    board_offset: Option<Point>,
    last: Point,
}
impl Agent {
    fn new(goal: &Goal) -> Self {
        Self {
            goal: goal.clone(),
            track: Track::default(),
            route: None,
            search: None,
            board_offset: None,
            last: [0.; 3],
        }
    }
    fn report(&self) -> Value {
        let mut r = json!(self.track);
        r["target"] = json!(self.goal.to);
        r["profile"] = json!(self.goal.profile);
        r["speed"] = json!(self.goal.speed);
        r
    }
    fn fail(&mut self, block: Block) {
        self.track.blocked = Some(block);
        self.track.status = "blocked".into();
        self.track.next = None;
        self.track.link = None;
        self.track.phase = Phase::Ground;
        self.board_offset = None;
        self.route = None;
        self.search = None;
    }
    fn invalidate(&mut self, block: Block) {
        self.track.invalidated = Some(block);
        self.track.invalidations += 1;
        self.track.stuck = 0;
        self.track.index = 0;
        self.track.points = 0;
        self.track.phase = Phase::Ground;
        self.board_offset = None;
        self.track.status.clear();
        self.route = None;
        self.search = None;
    }
    fn update_route(&mut self, v: &View<'_>, at: Point, budget: usize) -> Result<()> {
        let changed = self.track.navigation_revision != v.revision;
        self.track.navigation_revision.clone_from(&v.revision);
        self.track.expansions = 0;
        let shift = dist(at, self.last);
        let jump = shift > self.goal.speed / crate::HZ as f32 * 1.4 + 0.2;
        if self.track.phase == Phase::Ground {
            if self.route.is_some() && jump {
                self.invalidate(Block::new("actorMoved", None, None));
            } else if self.route.is_some()
                && self.track.status == "moving"
                && shift < self.goal.speed / crate::HZ as f32 * 0.03
            {
                self.track.stuck += 1;
                if self.track.stuck >= 12 {
                    self.invalidate(Block::new("noProgress", None, None))
                }
            } else {
                self.track.stuck = 0
            }
            if let Some(path) = &self.route
                && changed
            {
                let start = self.track.index.saturating_sub(1).min(path.cells.len() - 1);
                if let Some((_, block)) = path.verify(v, start)? {
                    self.invalidate(block)
                }
            }
        }
        self.last = at;
        if self.route.is_some() {
            return Ok(());
        }
        if self.track.status == "blocked"
            && !changed
            && !jump
            && self
                .track
                .blocked
                .as_ref()
                .is_some_and(|v| v.reason != "changedDuringSearch")
        {
            return Ok(());
        }
        self.track.blocked = None;
        self.track.link = None;
        self.track.next = None;
        self.track.status = "planning".into();
        if self
            .search
            .as_ref()
            .is_some_and(|q| Some(q.start) != v.layer.pick(at))
        {
            self.invalidate(Block::new("actorMoved", None, None));
            self.track.status = "planning".into();
        }
        if self.search.is_none() {
            self.track.plans += 1;
            match Search::new(v, at, self.goal.to)? {
                Ok(s) => self.search = Some(s),
                Err(reason) => {
                    self.fail(reason);
                    return Ok(());
                }
            }
        }
        let search = self.search.as_mut().unwrap();
        let prior = search.expansions;
        let result = search.advance(v, &self.goal.profile, self.goal.to, budget, MAX_SEARCH)?;
        let spent = search.expansions - prior;
        self.track.expansions = spent;
        self.track.total_expansions += spent;
        match result {
            Outcome::Ready(route, _) => {
                self.track.index = 0;
                self.track.points = route.cells.len();
                self.route = Some(route);
                self.search = None;
            }
            Outcome::Failed(reason) => {
                let hit = search
                    .blockers
                    .first()
                    .cloned()
                    .filter(|_| reason.reason == "disconnected")
                    .unwrap_or(reason);
                self.fail(hit);
            }
            Outcome::Pending => {}
        }
        Ok(())
    }

    fn direct(&mut self, v: &View<'_>, at: Point) -> Result<CharacterMove> {
        let profile = v.profile();
        let stationary = || profile.controller([0.; 3]);
        let Some(path) = &self.route else {
            return Ok(stationary());
        };
        let pose = v.physics.pose(v.actor.as_deref().unwrap()).unwrap();
        let threshold = (self.goal.speed / crate::HZ as f32 * 0.26).clamp(0.002, 0.035);
        let height_tol = v.layer.height_tolerance();
        let mut target = self.goal.to;
        self.track.status = "moving".into();
        self.track.link = None;
        while self.track.index < path.cells.len() {
            let i = self.track.index;
            let next = v.at(path.cells[i]);
            // A ride is an ordinary physical interaction: walk from a
            // landing onto a docked deck, stand still for carry, then walk off.
            if i > 0
                && let Some(&index) = path.links.get(&(i - 1))
            {
                let link = &v.mesh.config.links[index as usize];
                self.track.link = Some(link.id.clone());
                if let Some(ride) = &link.ride {
                    let pair = v.layer.links[index as usize]
                        .as_ref()
                        .map_err(Clone::clone)?;
                    let (board, exit) = if pair[0] == path.cells[i - 1] {
                        (ride.board, ride.exit)
                    } else {
                        (ride.exit, ride.board)
                    };
                    let aboard = pose.grounded && pose.support == link.body;
                    if self.track.phase == Phase::Ground {
                        if !v.dock(link, board, ride.tolerance)? {
                            self.track.next = Some(board);
                            self.track.status = "waiting".into();
                            return Ok(stationary());
                        }
                        let deck = link
                            .body
                            .as_deref()
                            .and_then(|id| v.physics.pose(id))
                            .ok_or("missing boarding platform")?;
                        let orientation = glam::Quat::from_array(deck.rotation).normalize();
                        self.board_offset = Some(
                            (orientation.conjugate()
                                * (Vec3::from(board) - Vec3::from(deck.translation)))
                            .to_array(),
                        );
                        self.track.phase = Phase::Board;
                    }
                    if self.track.phase == Phase::Board {
                        // A departure may overlap the walk to the marker.
                        // Keep aiming for that point on the deck as it moves.
                        let marker = if aboard && let Some(offset) = self.board_offset {
                            let deck = link
                                .body
                                .as_deref()
                                .and_then(|id| v.physics.pose(id))
                                .ok_or("missing occupied platform")?;
                            let orientation = glam::Quat::from_array(deck.rotation).normalize();
                            (Vec3::from(deck.translation) + orientation * Vec3::from(offset))
                                .to_array()
                        } else {
                            board
                        };
                        if aboard && dist(at, marker) <= threshold.max(0.04) {
                            self.track.phase = Phase::Ride;
                        } else if !aboard && !v.dock(link, board, ride.tolerance)? {
                            self.track.phase = Phase::Ground;
                            self.board_offset = None;
                            self.track.status = "waiting".into();
                            self.track.next = Some(board);
                            return Ok(stationary());
                        } else {
                            target = marker;
                            self.track.status = "boarding".into();
                            break;
                        }
                    }
                    if self.track.phase == Phase::Ride {
                        if !aboard {
                            self.fail(Block::new("lostPlatform", link.body.as_deref(), Some(link)));
                            return Ok(stationary());
                        }
                        self.track.blocked = None;
                        if v.dock(link, exit, ride.tolerance)?
                            && dist(at, exit) <= ride.tolerance.max(0.08)
                        {
                            if let Some(hit) = v.blocked(at, next, Some(link))? {
                                self.track.status = "waiting".into();
                                self.track.blocked = Some(hit);
                                self.track.next = Some(next);
                                return Ok(stationary());
                            }
                            self.track.phase = Phase::Depart;
                        } else {
                            self.track.next = Some(exit);
                            self.track.status = "riding".into();
                            return Ok(stationary());
                        }
                    }
                    self.track.status = "departing".into();
                }
            }
            if dist(at, next) <= threshold && (at[1] - next[1]).abs() <= height_tol {
                if self.track.phase == Phase::Depart {
                    // The deck can keep moving and blockers can move ahead
                    // during a ride. Recheck the land-side suffix on exit.
                    self.track.navigation_revision.clear();
                }
                self.track.phase = Phase::Ground;
                self.board_offset = None;
                self.track.index += 1;
                self.track.link = None;
                continue;
            }
            target = next;
            break;
        }
        let last = self.track.index >= path.cells.len();
        if last
            && dist(at, target) <= self.goal.acceptance
            && (at[1] - target[1]).abs() <= height_tol
            && pose.grounded
        {
            self.track.next = None;
            self.track.status = "arrived".into();
            return Ok(stationary());
        }
        self.track.next = Some(target);
        let delta = horizontal(target) - horizontal(at);
        let speed = self.goal.speed / crate::HZ as f32;
        let d = delta.clamp_length_max(speed);
        Ok(profile.controller([d.x, 0., d.y]))
    }
    fn step(&mut self, v: &View<'_>, goal: &Goal, budget: usize) -> Result<CharacterMove> {
        if self.goal.profile != goal.profile || self.goal.to != goal.to {
            *self = Self::new(goal);
        } else {
            self.goal.speed = goal.speed;
            self.goal.acceptance = goal.acceptance;
        }
        let at = v
            .profile()
            .check_actor(v.physics, v.actor.as_deref().unwrap())?;
        self.update_route(v, at, budget)?;
        self.direct(v, at)
    }
}

/// Only active goals and partially completed frontiers enter a snapshot.
/// Idle games pay no per-tick path cost and never serialize polygon data.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Agents {
    tick: u32,
    spent: usize,
    queries: usize,
    followers: BTreeMap<String, Agent>,
    /// Coarse routes of followers in a streamed world.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    long: BTreeMap<String, coarse::Plan>,
}
impl Agents {
    fn begin(&mut self, tick: u32) {
        if self.tick != tick {
            self.tick = tick;
            self.spent = 0;
            self.queries = 0;
        }
    }
    pub fn report(&self, id: &str) -> Option<Value> {
        let mut r = self.followers.get(id).map(Agent::report)?;
        if let Some(plan) = self.long.get(id) {
            r["longRange"] = plan.report();
        }
        Some(r)
    }
    pub fn inspect(&self, id: &str) -> Option<Value> {
        let a = self.followers.get(id)?;
        let mut v = a.report();
        v["ticket"] = json!(a.route);
        v["visited"] = json!(a.search.as_ref().map(Search::len));
        v["blockers"] = json!(a.search.as_ref().map(|s| &s.blockers));
        Some(v)
    }
    /// Compressed physical waypoints for inspection, with the current
    /// corridor retained separately so callers can recheck live blockers.
    #[cfg(any(test, feature = "compiler"))]
    pub fn details(
        &self,
        mesh: &Mesh,
        t: &Terrain,
        p: &Physics,
        id: &str,
    ) -> Result<Option<Value>> {
        let Some(a) = self.followers.get(id) else {
            return Ok(None);
        };
        let mut result = self.inspect(id).unwrap();
        if let Some(route) = &a.route {
            let view = View::new(mesh, t, p, &a.goal.profile, Some(id))?;
            if route.mesh_revision == mesh.revision
                && route
                    .cells
                    .iter()
                    .all(|&k| (k as usize) < view.layer.spans.len())
            {
                result["path"] = json!(route.path(&view));
            }
        }
        Ok(Some(result))
    }
    pub fn summary(&self) -> Value {
        json!({"tick":self.tick,"spent":self.spent,"queries":self.queries,
            "followers":self.followers.iter().map(|(id,a)|json!({"id":id,"status":a.track.status,
                "target":a.goal.to,"index":a.track.index,"visited":a.search.as_ref().map(Search::len)})).collect::<Vec<_>>()})
    }
    pub fn query(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
    ) -> Result<Value> {
        self.begin(tick);
        if self.queries >= 16 {
            return Err("at most 16 navigation queries per tick".into());
        }
        self.queries += 1;
        let mut value = query.clone();
        let op = value
            .as_object_mut()
            .ok_or("navigation query object expected")?
            .remove("type");
        match op.as_ref().and_then(Value::as_str) {
            Some("route") => {
                let request: Request = serde_json::from_value(value).map_err(|e| e.to_string())?;
                let max = mesh.config.expansions_per_tick.saturating_sub(self.spent);
                let result = mesh.route(t, physics, &request, max)?;
                self.spent += result["expansions"].as_u64().unwrap_or(0) as usize;
                if result.to_string().len() > 32768 {
                    return Err(
                        "route query exceeds 32 KiB. Choose a closer goal or use navigate".into(),
                    );
                }
                Ok(result)
            }
            Some("routeCheck") => {
                let request: Check = serde_json::from_value(value).map_err(|e| e.to_string())?;
                mesh.check(t, physics, &request)
            }
            _ => Err("expected route or routeCheck".into()),
        }
    }
    pub fn moves(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.begin(tick);
        if goals.len() > MAX_FOLLOWERS {
            return Err(format!("at most {MAX_FOLLOWERS} active navigation goals"));
        }
        self.followers.retain(|key, _| goals.contains_key(key));
        self.long.retain(|key, _| goals.contains_key(key));
        let mut result = BTreeMap::new();
        if goals.is_empty() {
            return Ok(result);
        }
        let start = tick as usize % goals.len();
        for (id, goal) in goals.iter().cycle().skip(start).take(goals.len()) {
            goal.validate()?;
            let view = View::new(mesh, t, physics, &goal.profile, Some(id))?;
            let steered;
            let goal = match &mesh.tiled {
                Some(tiled) => {
                    let at = view.profile().check_actor(physics, id)?;
                    let prior = self.followers.get(id);
                    let failed = prior.is_some_and(|a| a.track.status == "blocked");
                    let current = prior.map(|a| a.goal.to);
                    steered = self.long.entry(id.clone()).or_default().steer(tiled, &view, goal, at, failed, current);
                    &steered
                }
                None if goal.cell.is_some() => return Err("navigate cell goals need a streamed world".into()),
                None => goal,
            };
            let state = self
                .followers
                .entry(id.clone())
                .or_insert_with(|| Agent::new(goal));
            let budget = mesh.config.expansions_per_tick.saturating_sub(self.spent);
            let intent = state.step(&view, goal, budget)?;
            self.spent += state.track.expansions;
            result.insert(id.clone(), intent);
        }
        Ok(result)
    }
}
