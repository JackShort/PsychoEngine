//! One held movement intent. Plans resumably and follows floor spans with
//! one MoveAndSlide per simulation tick. No path may teleport a character.
use super::*;
use avoid::{Mover, Steer};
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
fn priority() -> f32 {
    1.
}
fn standard(v: &f32) -> bool {
    *v == 1.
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
    /// Steer around other agents. A goal that opts out is still avoided.
    #[serde(default = "enabled", skip_serializing_if = "Clone::clone")]
    pub avoid: bool,
    /// A larger value takes a smaller share of each mutual correction.
    #[serde(default = "priority", skip_serializing_if = "standard")]
    pub priority: f32,
    /// Most expansions spent looking for one route. Unlimited when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<usize>,
    /// The level `to` is in, when it may not be the loaded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_level: Option<String>,
    /// Where to leave the loaded level, in place of the edge of its bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Point>,
}
impl Goal {
    fn validate(&self) -> Result<()> {
        if !valid_id(&self.profile)
            || !finite(self.to)
            || !(0.02..=18.).contains(&self.speed)
            || !(0.002..=1.).contains(&self.acceptance)
            || !(0.01..=100.).contains(&self.priority)
            || self.to_level.as_deref().is_some_and(|id| !valid_id(id))
            || self.exit.is_some_and(|p| !finite(p))
            || self.budget == Some(0)
        {
            return Err("navigate needs a named profile, destination foot position, speed 0.02–18 m/s, acceptance 0.002–1 m, priority 0.01–100 and a budget of at least 1 expansion".into());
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
    /// On the timed course of a jump, drop or climb.
    Hop,
    /// In the air with no course left. Falls until something holds it.
    Fall,
}
fn rest(n: &u16) -> bool {
    *n == 0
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
    /// Ticks into the current course or fall.
    #[serde(default, skip_serializing_if = "rest")]
    hop: u16,
    /// Set while the follower holds at the end of the loaded level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handoff: Option<cross::Handoff>,
}
/// Ticks a follower waits after it spent its search budget.
const RETRY: u8 = 60;
/// The search spending of a goal with a budget. It outlives a goal that
/// moves, so a target on the run cannot start the count again.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
struct Spending {
    spent: usize,
    wait: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Agent {
    goal: Goal,
    track: Track,
    route: Option<Ticket>,
    search: Option<Search>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    board_offset: Option<Point>,
    last: Point,
    #[serde(default, skip_serializing_if = "Steer::is_idle")]
    steer: Steer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spending: Option<Spending>,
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
            steer: Steer::default(),
            spending: goal.budget.map(|_| Spending::default()),
        }
    }
    /// Whether the last search ended for want of budget. The goal may still
    /// be reachable.
    fn exhausted(&self) -> bool {
        self.track.blocked.as_ref().is_some_and(|b| b.reason == EXHAUSTED)
    }
    fn report(&self) -> Value {
        let mut r = json!(self.track);
        r["target"] = json!(self.goal.to);
        r["profile"] = json!(self.goal.profile);
        r["speed"] = json!(self.goal.speed);
        if let Some(level) = &self.goal.to_level {
            r["toLevel"] = json!(level)
        }
        if let (Some(limit), Some(s)) = (self.goal.budget, self.spending) {
            r["search"] = json!({"budget":limit,"spent":s.spent,"retryIn":s.wait});
        }
        if !self.steer.is_idle() {
            let s = &self.steer;
            r["avoidance"] = json!({"neighbors":s.neighbors,"nearest":s.nearest,
                "steering":s.pressed,"yielding":s.give>0,"stalled":s.stall});
        }
        r
    }
    fn fail(&mut self, block: Block) {
        self.track.blocked = Some(block);
        self.track.status = "blocked".into();
        self.track.handoff = None;
        self.track.next = None;
        self.track.link = None;
        self.track.phase = Phase::Ground;
        self.track.hop = 0;
        self.board_offset = None;
        self.route = None;
        self.search = None;
    }
    fn invalidate(&mut self, block: Block) {
        self.track.invalidated = Some(block);
        self.track.handoff = None;
        self.track.invalidations += 1;
        self.track.stuck = 0;
        self.track.index = 0;
        self.track.points = 0;
        // A body in the air has to come down before it can plan again.
        let airborne = matches!(self.track.phase, Phase::Hop | Phase::Fall);
        self.track.phase = if airborne { Phase::Fall } else { Phase::Ground };
        self.track.hop = 0;
        self.board_offset = None;
        self.track.status.clear();
        self.route = None;
        self.search = None;
    }
    /// The mesh was repaired. A route through an untouched part of it is
    /// carried over to the new revision. Any other route is planned again.
    pub(super) fn remesh(&mut self, revision: &str, touched: &BTreeMap<String, BTreeSet<Cell>>) {
        let Some(set) = touched.get(&self.goal.profile) else {
            return;
        };
        // A frontier that never saw a repaired cell is still exact.
        if self.search.as_ref().is_some_and(|s| s.touches(set)) {
            self.search = None;
        }
        let Some(route) = &mut self.route else {
            return;
        };
        let hit = route.cells.iter().any(|c| set.contains(c));
        if hit {
            self.invalidate(Block::new("meshChanged", None, None));
        } else {
            route.mesh_revision = revision.into();
        }
    }
    /// A replanned walk starts in the cell under the feet. Its centre may
    /// already be behind the actor on the very first, validated edge. Only
    /// continue along that edge, never cut across a bend or enter a link
    /// without visiting its takeoff point.
    fn first_waypoint(v: &View<'_>, at: Point, path: &Ticket) -> Result<usize> {
        let first = path.cells[0];
        if !v.profile().medium.is_walk()
            || path.links.contains_key(&0)
            || v.layer.pick(at) != Some(first)
        {
            return Ok(0);
        }
        let origin = horizontal(v.at(first));
        let next = path.cells.get(1).map_or(path.to, |&cell| v.at(cell));
        let edge = horizontal(next) - origin;
        let offset = horizontal(at) - origin;
        let along = offset.dot(edge);
        // The bake reserves the profile's padding on both sides. Allow only
        // millimetre-scale controller drift within that clearance.
        let tolerance = v.profile().padding.min(0.002);
        let ahead = along > 0.
            && along <= edge.length_squared()
            && offset.perp_dot(edge).abs() <= tolerance * edge.length();
        Ok(usize::from(ahead && v.blocked(at, next, None)?.is_none()))
    }

    fn update_route(
        &mut self,
        v: &View<'_>,
        at: Point,
        budget: usize,
        leave: Option<&cross::Leave>,
    ) -> Result<()> {
        let changed = self.track.navigation_revision != v.revision;
        self.track.navigation_revision.clone_from(&v.revision);
        self.track.expansions = 0;
        // A body in a volume also makes progress straight up or down.
        let shift = if v.profile().medium.is_walk() {
            dist(at, self.last)
        } else {
            (Vec3::from(at) - Vec3::from(self.last)).length()
        };
        let jump = shift > self.goal.speed / crate::HZ as f32 * 1.4 + 0.2;
        if self.track.phase == Phase::Ground {
            if self.route.is_some() && jump {
                self.invalidate(Block::new("actorMoved", None, None));
            } else if self.route.is_some()
                && self.track.status == "moving"
                && !self.steer.crowded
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
        if let Some(s) = &mut self.spending
            && s.wait > 0
        {
            // Remember a change until the next try.
            if changed || jump {
                self.track.navigation_revision.clear();
            }
            s.wait -= 1;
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
            .is_some_and(|q| Some(q.stood.unwrap_or(q.start)) != v.layer.pick(at))
        {
            self.invalidate(Block::new("actorMoved", None, None));
            self.track.status = "planning".into();
        }
        if self.search.is_none() {
            self.track.plans += 1;
            let begun = match leave {
                Some(leave) => leave.search(v, at)?,
                None => Search::new(v, at, self.goal.to)?,
            };
            match begun {
                Ok(s) => self.search = Some(s),
                Err(reason) => {
                    self.fail(reason);
                    return Ok(());
                }
            }
        }
        let search = self.search.as_mut().unwrap();
        let prior = search.expansions;
        let to = leave.and_then(|l| l.exit).unwrap_or(self.goal.to);
        let left = match (self.goal.budget, self.spending) {
            (Some(limit), Some(s)) => limit.saturating_sub(s.spent),
            _ => usize::MAX,
        };
        let result = search.advance(v, &self.goal.profile, to, budget.min(left), MAX_SEARCH)?;
        let spent = search.expansions - prior;
        if let Some(s) = &mut self.spending {
            // Only an answer closes the count. A search that a change in the
            // world cut short goes on with what is left.
            let open = match &result {
                Outcome::Pending => true,
                Outcome::Ready(..) => false,
                Outcome::Failed(b) => b.reason == "changedDuringSearch",
            };
            s.spent = if open { s.spent + spent } else { 0 };
        }
        self.track.expansions = spent;
        self.track.total_expansions += spent;
        match result {
            Outcome::Ready(route, _) => {
                self.track.index = Self::first_waypoint(v, at, &route)?;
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
            Outcome::Pending if spent == left => {
                // A search that began on a partly spent count, as after a
                // stream change, has not shown what a whole budget finds.
                let whole = self.goal.budget.is_none_or(|limit| search.expansions >= limit);
                self.fail(Block::new(EXHAUSTED, None, None));
                if !whole {
                    self.track.navigation_revision.clear();
                }
                self.spending = Some(Spending { spent: 0, wait: RETRY });
            }
            Outcome::Pending => {}
        }
        Ok(())
    }

    // A ground link joins two baked landings directly. It reserves the gap
    // between them, so intermediate floor spans need not be on the ticket.
    // Accept only the current crossing, within one body radius of its
    // centre line. A shove out of the opening or onto another floor must
    // still replan. Rides and airborne courses have their own followers.
    fn on_crossing(&self, layer: &bake::Layer, config: &Config, at: Point) -> bool {
        if self.track.link.is_none() || self.track.phase != Phase::Ground {
            return false;
        }
        let Some(path) = &self.route else { return false };
        let i = self.track.index;
        let Some(&id) = i.checked_sub(1).and_then(|k| path.links.get(&k)) else {
            return false;
        };
        let link = layer.link(config, id);
        if link.kind.hop() || link.ride.is_some() {
            return false;
        }
        let a = layer.spans[path.cells[i - 1] as usize].at;
        let b = layer.spans[path.cells[i] as usize].at;
        let offset = horizontal(at) - horizontal(a);
        let edge = horizontal(b) - horizontal(a);
        let t = offset.dot(edge) / edge.length_squared();
        (0.0..=1.0).contains(&t)
            && (offset - edge * t).length() <= layer.profile.radius.min(0.5 * link.width)
            && (at[1] - (a[1] + (b[1] - a[1]) * t)).abs() <= layer.height_tolerance()
    }

    /// Pushed off its corridor with no joined cell leading back onto it.
    fn astray(&self, v: &View<'_>, at: Point) -> bool {
        let (Some(path), Some(here)) = (&self.route, v.layer.pick(at)) else {
            return false;
        };
        let from = self.track.index.min(path.cells.len() - 1);
        let near = from.saturating_sub(1)..(from + 4).min(path.cells.len());
        !path.cells[near].contains(&here)
            && !self.on_crossing(v.layer, &v.mesh.config, at)
            && !v.layer.spans[here as usize]
                .edges
                .iter()
                .any(|e| e.link.is_none() && e.to == path.cells[from])
    }
    fn direct(
        &mut self,
        v: &View<'_>,
        at: Point,
        leave: Option<&cross::Leave>,
    ) -> Result<CharacterMove> {
        let profile = v.profile();
        let stationary = || profile.controller([0.; 3]);
        if self.steer.loose > 0
            && !self.steer.crowded
            && self.track.phase == Phase::Ground
            && self.astray(v, at)
        {
            // Giving way can end rooms away from the plan. Start again here.
            self.invalidate(Block::new("displaced", None, None));
            self.track.status = "planning".into();
            return Ok(stationary());
        }
        let Some(path) = &self.route else {
            return Ok(stationary());
        };
        let pose = v.physics.pose(v.actor.as_deref().unwrap()).unwrap();
        let threshold = (self.goal.speed / crate::HZ as f32 * 0.26).clamp(0.002, 0.035);
        let height_tol = v.layer.height_tolerance();
        let volume = !profile.medium.is_walk();
        // On a floor a point is reached in plan, within a height band. In a
        // volume it is reached in space.
        let reached = |p: Point, tolerance: f32| {
            if volume {
                (Vec3::from(at) - Vec3::from(p)).length() <= tolerance
            } else {
                dist(at, p) <= tolerance && (at[1] - p[1]).abs() <= height_tol
            }
        };
        // A route that leaves the level ends at its exit, not at the goal.
        let mut target = path.to;
        self.track.status = "moving".into();
        self.track.handoff = None;
        self.track.link = None;
        self.steer.free = true;
        // After a sidestep the walker is beside its corridor. Standing in a
        // route cell counts as passing it, as long as no link starts there.
        if self.steer.loose > 0
            && let Some(here) = v.layer.pick(at)
        {
            let from = self.track.index;
            let ahead = (from + 4).min(path.cells.len());
            let plain = |k: usize| !path.links.contains_key(&k) && (k == 0 || !path.links.contains_key(&(k - 1)));
            if let Some(k) = (from..ahead).rev().find(|&k| path.cells[k] == here)
                && (from..=k).all(plain)
            {
                self.track.index = k + 1;
            }
        }
        while self.track.index < path.cells.len() {
            let i = self.track.index;
            let next = v.at(path.cells[i]);
            // A ride is an ordinary physical interaction: walk from a
            // landing onto a docked deck, stand still for carry, then walk off.
            if i > 0
                && let Some(&index) = path.links.get(&(i - 1))
            {
                let link = v.link_at(index);
                self.track.link = Some(link.id.clone());
                if link.kind.hop() {
                    self.steer.free = false;
                    let from = v.at(path.cells[i - 1]);
                    if self.track.phase == Phase::Ground {
                        if let Some(hit) = v.hop(link, from, next)? {
                            self.track.status = "waiting".into();
                            self.track.blocked = Some(hit);
                            self.track.next = Some(next);
                            return Ok(stationary());
                        }
                        self.track.blocked = None;
                        self.track.phase = Phase::Hop;
                        self.track.hop = 0;
                    }
                    if self.track.phase == Phase::Hop {
                        let course = hop::Course::new(&profile.traversal, link.kind, from, next)
                            .map_err(|e| format!("{}: {e}", link.id))?;
                        let total = course.ticks();
                        let k = self.track.hop as u32 + 1;
                        let lag = Vec3::from(course.at(k)) - Vec3::from(at);
                        if k > total + 30 || lag.length() > hop::LAG {
                            // Something stopped the body in the air. Let it
                            // fall where it is and plan again from the floor.
                            self.invalidate(Block::new("missedLanding", None, Some(link)));
                            self.track.status = "falling".into();
                            return Ok(stationary());
                        }
                        self.track.hop = k as u16;
                        if k <= total {
                            self.track.status = link.kind.verb().into();
                            self.track.next = Some(next);
                            return Ok(hop::controller(profile, lag.to_array()));
                        }
                    }
                }
                if let Some(ride) = &link.ride {
                    self.steer.free = false;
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
            if reached(next, threshold) {
                if self.track.phase == Phase::Depart {
                    // The deck can keep moving and blockers can move ahead
                    // during a ride. Recheck the land-side suffix on exit.
                    self.track.navigation_revision.clear();
                }
                self.track.phase = Phase::Ground;
                self.track.hop = 0;
                self.board_offset = None;
                self.track.index += 1;
                self.track.link = None;
                continue;
            }
            target = next;
            break;
        }
        let last = self.track.index >= path.cells.len();
        if last && reached(target, self.goal.acceptance) && (volume || pose.grounded) {
            self.track.next = None;
            self.steer.free = false;
            let Some(leave) = leave else {
                self.track.status = "arrived".into();
                return Ok(stationary());
            };
            // The rest of the way is in a level that is not loaded. Hold
            // here until the game script has made the swap.
            self.track.handoff = leave.handoff(v.layer, path.to);
            self.track.status = "handoff".into();
            return Ok(stationary());
        }
        self.track.next = Some(target);
        let speed = self.goal.speed / crate::HZ as f32;
        if volume {
            let d = (Vec3::from(target) - Vec3::from(at)).clamp_length_max(speed);
            return Ok(hop::controller(profile, d.to_array()));
        }
        let delta = horizontal(target) - horizontal(at);
        let d = delta.clamp_length_max(speed);
        Ok(profile.controller([d.x, 0., d.y]))
    }
    fn step(
        &mut self,
        v: &View<'_>,
        goal: &Goal,
        leave: Option<&cross::Leave>,
        budget: usize,
    ) -> Result<CharacterMove> {
        if self.goal.profile != goal.profile
            || self.goal.to != goal.to
            || self.goal.to_level != goal.to_level
            || self.goal.exit != goal.exit
        {
            // A new destination in mid-air still has to come down first.
            let airborne = matches!(self.track.phase, Phase::Hop | Phase::Fall);
            let held = self.spending.filter(|_| self.goal.budget == goal.budget);
            let blocked = self.track.blocked.take().filter(|_| held.is_some_and(|s| s.wait > 0));
            *self = Self::new(goal);
            self.spending = held.or(self.spending);
            if blocked.is_some() {
                self.track.status = "blocked".into();
                self.track.blocked = blocked;
            }
            if airborne {
                self.track.phase = Phase::Fall;
            }
        } else {
            if self.goal.budget != goal.budget {
                self.spending = goal.budget.map(|_| Spending::default());
                if self.exhausted() {
                    self.track.navigation_revision.clear();
                }
            }
            self.goal.clone_from(goal);
        }
        // Streaming can renumber a destination or just one open cell while
        // the cell under the actor keeps its index. Drop old indices before
        // looking up the next step, including during traversal of a link.
        if self.search.as_ref().is_some_and(|s| !s.matches_tiles(v.mesh))
            || self.route.as_ref().is_some_and(|r| r.mesh_revision != v.mesh.revision)
        {
            self.invalidate(Block::new("meshChanged", None, None));
        }
        self.steer.free = false;
        let actor = v.actor.as_deref().unwrap();
        let at = v.profile().check_actor(v.physics, actor)?;
        // If a lateral move contacts an unwalkable rounded edge without
        // support, horizontal motion alone can neither step nor slide down
        // it. Settle under gravity only over a verified short landing.
        if self.track.phase == Phase::Ground && v.profile().medium.is_walk() {
            let pose = v.physics.pose(actor).unwrap();
            let p = v.profile();
            if !pose.grounded
                && p.step_height > 0.
                && (self.track.hop > 0
                    || pose.movement.as_ref().is_some_and(|m| {
                        m.blocked
                            && m.hits
                                .iter()
                                .any(|h| h.normal[1] > 0. && h.normal[1] < p.floor_normal())
                    }))
            {
                let mut filter = p.filter(Some(actor));
                filter.terrain = p.terrain;
                let query = PhysicsQuery::Ray {
                    origin: at,
                    direction: [0., -1., 0.],
                    distance: p.step_height,
                    filter,
                };
                if let Some(h) = v.physics.query(v.terrain, &query)?.first()
                    && h.normal[1] >= p.floor_normal()
                    && h.distance > 0.
                    && (h.id == GROUND_ID
                        || v.physics
                            .body(&h.id)
                            .is_some_and(|b| b.kind == BodyKind::Static))
                {
                    if self.track.hop == 0 {
                        self.invalidate(Block::new("supportLost", None, None));
                        self.track.next = None;
                        self.track.expansions = 0;
                        self.track.status = "falling".into();
                    }
                    self.last = at;
                    self.track.hop += 1;
                    if self.track.hop > crate::HZ as u16 {
                        self.fail(Block::new("startBlocked", None, None));
                        return Ok(p.controller([0.; 3]));
                    }
                    let mut fall = hop::fall(p, self.track.hop as u32);
                    fall.displacement[1] = fall.displacement[1].max(-h.distance);
                    return Ok(fall);
                }
            }
            self.track.hop = 0;
        }
        if self.track.phase == Phase::Fall {
            self.last = at;
            self.track.expansions = 0;
            if v.physics.pose(actor).unwrap().grounded || self.track.hop >= 600 {
                self.track.phase = Phase::Ground;
                self.track.hop = 0;
            } else {
                self.track.hop += 1;
                self.track.status = "falling".into();
                self.track.next = None;
                self.track.link = None;
                return Ok(hop::fall(v.profile(), self.track.hop as u32));
            }
        }
        self.update_route(v, at, budget, leave)?;
        self.direct(v, at, leave)
    }
}

/// Only active goals and partially completed frontiers enter a snapshot.
/// Idle games pay no per-tick path cost and never serialize polygon data.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Agents {
    pub(super) tick: u32,
    spent: usize,
    queries: usize,
    pub(super) followers: BTreeMap<String, Agent>,
    /// Coarse routes of followers in a streamed world.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    long: BTreeMap<String, coarse::Plan>,
    /// Where the mesh differs from the bake after a runtime rebake.
    #[serde(default, skip_serializing_if = "rebake::Patch::is_empty")]
    pub(super) patch: rebake::Patch,
    #[serde(skip)]
    pub(super) cache: rebake::Cache,
}
impl Agents {
    pub(super) fn begin(&mut self, tick: u32) {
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
        let mut out = json!({"tick":self.tick,"spent":self.spent,"queries":self.queries,
            "followers":self.followers.iter().map(|(id,a)|json!({"id":id,"status":a.track.status,
                "target":a.goal.to,"index":a.track.index,"visited":a.search.as_ref().map(Search::len)})).collect::<Vec<_>>()});
        if !self.patch.is_empty() {
            out["rebake"] = self.patch.summary()
        }
        out
    }
    pub fn query(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
        frame: &Frame<'_>,
    ) -> Result<Value> {
        self.query_with_water(mesh, t, physics, tick, query, frame, None)
    }
    pub fn query_with_water(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        query: &Value,
        frame: &Frame<'_>,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Value> {
        self.begin(tick);
        self.sync(mesh, t, physics, water)?;
        let live = self.current(mesh);
        let mesh = live.as_deref().unwrap_or(mesh);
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
                let result = mesh.route_in(t, physics, &request, max, frame)?;
                self.spent += result["expansions"].as_u64().unwrap_or(0) as usize;
                Ok(result)
            }
            Some("routeCheck") => {
                let request: Check = serde_json::from_value(value).map_err(|e| e.to_string())?;
                mesh.check(t, physics, &request)
            }
            _ => Err("expected route or routeCheck".into()),
        }
    }
    /// Second pass over one frozen frame: the wishes of every follower and
    /// the accepted motion of every other round body. Order does not matter.
    fn steer(
        &mut self,
        mesh: &Mesh,
        physics: &Physics,
        goals: &BTreeMap<String, Goal>,
        others: Vec<Mover>,
        result: &mut BTreeMap<String, CharacterMove>,
    ) -> Result<()> {
        let hz = crate::HZ as f32;
        let mut movers = Vec::with_capacity(goals.len());
        for (id, goal) in goals {
            let profile = &mesh.layer(&goal.profile)?.profile;
            let state = &self.followers[id];
            let [x, y, z] = state.last;
            let d = result[id].displacement;
            let moved = physics
                .pose(id)
                .and_then(|p| p.movement.as_ref())
                .map_or([0.; 3], |m| m.displacement);
            movers.push(Mover {
                id: id.clone(),
                at: vec2(x, z),
                span: [y, y + profile.height],
                radius: profile.radius,
                velocity: vec2(moved[0], moved[2]) * hz,
                wish: vec2(d[0], d[2]) * hz,
                priority: goal.priority,
                layer: profile.layer,
                mask: profile.mask,
                steer: goal.avoid && state.steer.free,
                give: state.steer.give > 0,
            });
        }
        if !movers.iter().any(|m| m.steer) {
            for state in self.followers.values_mut() {
                state.steer = Steer {
                    sent: state.steer.sent,
                    ..Default::default()
                };
            }
            return Ok(());
        }
        let followers = movers.len();
        movers.extend(others);
        for i in 0..followers {
            let id = &movers[i].id;
            let goal = &goals[id];
            let state = self.followers.get_mut(id).unwrap();
            let moved = movers[i].velocity.length() / hz;
            if !movers[i].steer {
                let d = result[id].displacement;
                state.steer = Steer {
                    sent: [d[0], d[2]],
                    ..Default::default()
                };
                continue;
            }
            let layer = mesh.layer(&goal.profile)?;
            let at = state.last;
            let here = layer.pick(at);
            // The plain graph intentionally has no edge across the portal.
            // Keep the follower's checked step available to the solver, but
            // never grant this exception to a lateral avoidance candidate.
            let crossing = state.on_crossing(layer, &mesh.config, at);
            let allowed = |v: Vec2| {
                (crossing && v == movers[i].wish)
                    || here.is_none_or(|cell| avoid::onto(layer, cell, at, v / hz))
            };
            let free = |_: Vec2| true;
            // Without a neighbour the route's own step is kept bit for bit.
            let bound: &dyn Fn(Vec2) -> bool = if state.steer.loose > 0 { &allowed } else { &free };
            let mut out = avoid::solve(i, &movers, &mesh.config.avoidance, goal.speed, bound);
            if out.pressed && state.steer.loose == 0 {
                out = avoid::solve(i, &movers, &mesh.config.avoidance, goal.speed, &allowed);
            }
            state.steer.settle(&out, moved, movers[i].wish.length() / hz);
            state.steer.nearest = out.nearest.map(|j| movers[j].id.clone());
            let step = out.velocity / hz;
            state.steer.sent = [step.x, step.y];
            if out.pressed {
                let intent = result.get_mut(id).unwrap();
                intent.displacement[0] = step.x;
                intent.displacement[2] = step.y;
            }
        }
        Ok(())
    }
    pub fn moves(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.travel(mesh, t, physics, tick, goals, &Frame::default())
    }
    /// One tick of every follower, in a level that sits among others.
    pub fn travel(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
        frame: &Frame<'_>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.travel_with_water(mesh, t, physics, tick, goals, frame, None)
    }
    pub fn travel_with_water(
        &mut self,
        mesh: &Mesh,
        t: &Terrain,
        physics: &Physics,
        tick: u32,
        goals: &BTreeMap<String, Goal>,
        frame: &Frame<'_>,
        water: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.begin(tick);
        self.sync(mesh, t, physics, water)?;
        let live = self.current(mesh);
        let mesh = live.as_deref().unwrap_or(mesh);
        let _ = MAX_FOLLOWERS;
        self.followers.retain(|key, _| goals.contains_key(key));
        self.long.retain(|key, _| goals.contains_key(key));
        let mut result = BTreeMap::new();
        if goals.is_empty() {
            return Ok(result);
        }
        let start = tick as usize % goals.len();
        let steering = mesh.config.avoidance.enabled;
        // Followers that are under way resolve each other by steering. One
        // that has stopped is an obstacle again and routes plan around it.
        let mut crowds = BTreeMap::new();
        let mut others = vec![];
        if steering {
            let mut mobile = goals
                .keys()
                .filter(|id| {
                    // Two followers stopped by each other would wait for
                    // ever. Only a block by the world makes one an obstacle.
                    self.followers.get(*id).is_none_or(|a| match a.track.status.as_str() {
                        "arrived" | "handoff" => false,
                        "blocked" => a
                            .track
                            .blocked
                            .as_ref()
                            .and_then(|b| b.body.as_ref())
                            .is_some_and(|body| goals.contains_key(body)),
                        _ => true,
                    })
                })
                .cloned()
                .collect::<BTreeSet<_>>();
            // A round body under way is steered around like a peer. Once it
            // rests, it blocks cells and the planner routes around it.
            for (id, _) in physics.poses() {
                if !goals.contains_key(id)
                    && let Some(other) = Mover::other(mesh, physics, id)
                {
                    if other.velocity.length_squared() > 0.0025 {
                        mobile.insert(other.id.clone());
                    }
                    others.push(other);
                }
            }
            for goal in goals.values() {
                if !crowds.contains_key(&goal.profile) {
                    crowds.insert(
                        goal.profile.clone(),
                        View::crowd(mesh, physics, &goal.profile, &mobile)?,
                    );
                }
            }
        }
        for (id, goal) in goals.iter().cycle().skip(start).take(goals.len()) {
            goal.validate()?;
            let view = match crowds.get(&goal.profile) {
                Some(shared) => View::member(shared, mesh, t, physics, &goal.profile, id)?,
                None => View::new(mesh, t, physics, &goal.profile, Some(id))?,
            };
            let steered;
            let resolved;
            let goal = match &mesh.tiled {
                Some(tiled) => {
                    // In a streamed world every cell is reachable without a
                    // swap. toLevel names the destination cell.
                    let goal = match goal.to_level.as_deref() {
                        Some(name) => {
                            resolved = coarse::named(goal, frame, tiled, name)?;
                            &resolved
                        }
                        None => goal,
                    };
                    let at = view.profile().check_actor(physics, id)?;
                    let prior = self.followers.get(id);
                    let failed = prior.is_some_and(|a| a.track.status == "blocked" && !a.exhausted());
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
            let leave = frame.leave(goal.to_level.as_deref(), goal.exit, goal.to)?;
            let intent = state.step(&view, goal, leave.as_ref(), budget)?;
            self.spent += state.track.expansions;
            result.insert(id.clone(), intent);
        }
        if steering {
            self.steer(mesh, physics, goals, others, &mut result)?;
        }
        Ok(result)
    }
}
