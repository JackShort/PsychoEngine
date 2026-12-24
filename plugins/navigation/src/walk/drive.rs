//! One held movement intent. Plans resumably and follows floor spans with
//! one MoveAndSlide per simulation tick. No path may teleport a character.
use super::*;
use avoid::{Mover, Steer};
use live::{Block, View};
use search::{Outcome, Search};
mod coarse;
mod stream;

pub(super) trait GoalExt {
    fn validate(&self) -> Result<()>;
}
impl GoalExt for Goal {
    fn validate(&self) -> Result<()> {
        if !valid_id(&self.profile)
            || !finite(self.to)
            || !(0.02..=18.).contains(&self.speed)
            || !(0.002..=1.).contains(&self.acceptance)
            || !(0.01..=100.).contains(&self.priority)
            || !(0. ..=100.).contains(&self.look_ahead)
            || self.to_level.as_deref().is_some_and(|id| !valid_id(id))
            || self.exit.is_some_and(|p| !finite(p))
            || self.budget == Some(0)
        {
            return Err("navigate needs a named profile, destination foot position, speed 0.02–18 m/s, acceptance 0.002–1 m, priority 0.01–100, lookAhead 0–100 m and a budget of at least 1 expansion".into());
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
/// What a follower that looks ahead steers for.
struct Aim {
    /// The route point it comes to next.
    next: usize,
    to: Point,
    /// Pushed so far aside that no straight way leads back.
    lost: bool,
    /// It steers for the end of the route.
    end: bool,
}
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
    route: Option<Lent<Ticket>>,
    search: Option<Lent<Search>>,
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
        if self.route.as_ref().is_some_and(|p| self.goal.partial && p.to != self.goal.to) {
            r["partial"] = json!(true);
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

    /// Whether a search has to go on before the follower knows its way.
    fn update_route(
        &mut self,
        v: &View<'_>,
        at: Point,
        leave: Option<&cross::Leave>,
    ) -> Result<bool> {
        let changed = self.track.navigation_revision != v.revision;
        self.track.navigation_revision.clone_from(&v.revision);
        self.track.expansions = 0;
        // A body in a volume also makes progress straight up or down.
        let shift = if v.profile().medium.is_walk() {
            dist(at, self.last)
        } else {
            (Vec3::from(at) - Vec3::from(self.last)).length()
        };
        let jump = shift > self.goal.speed / world::HZ as f32 * 1.4 + 0.2;
        if self.track.phase == Phase::Ground {
            if self.route.is_some() && jump {
                self.invalidate(Block::new("actorMoved", None, None));
            } else if self.route.is_some()
                && self.track.status == "moving"
                && !self.steer.crowded
                && shift < self.goal.speed / world::HZ as f32 * 0.03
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
            return Ok(false);
        }
        if let Some(s) = &mut self.spending
            && s.wait > 0
        {
            // Remember a change until the next try.
            if changed || jump {
                self.track.navigation_revision.clear();
            }
            s.wait -= 1;
            return Ok(false);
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
            return Ok(false);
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
                None if self.goal.partial => Search::toward(v, at, self.goal.to)?,
                None => Search::new(v, at, self.goal.to)?,
            };
            match begun {
                Ok(s) => self.search = Some(s.into()),
                Err(reason) => {
                    self.fail(reason);
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    /// Go on with the open search. All followers share the budget of a tick, so they take turns.
    fn search(
        &mut self,
        v: &View<'_>,
        budget: usize,
        leave: Option<&cross::Leave>,
    ) -> Result<CharacterMove> {
        let at = self.last;
        let search = self.search.as_mut().unwrap();
        let prior = search.expansions;
        let to = leave.and_then(|l| l.exit).or(search.near).unwrap_or(self.goal.to);
        let left = match (self.goal.budget, self.spending) {
            (Some(limit), Some(s)) => limit.saturating_sub(s.spent),
            _ => usize::MAX,
        };
        let budget = budget.min(left);
        // One that waits for its turn stays shared with the state before.
        let result = if budget == 0 && search.waits(v) {
            Outcome::Pending
        } else {
            search.advance(v, &self.goal.profile, to, budget, MAX_SEARCH)?
        };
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
                self.route = Some(route.into());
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
        self.direct(v, at, leave)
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
    /// Where a follower that looks ahead goes next: the furthest point of the route in reach of a
    /// straight line, and the route's next point after that. Nothing while a link is in use or its
    /// takeoff is underfoot, which take exact steps.
    fn ahead(&self, v: &View<'_>, at: Point) -> Result<Option<Aim>> {
        let look = self.goal.look_ahead;
        let Some(path) = self.route.as_ref().filter(|_| {
            look > 0. && self.track.phase == Phase::Ground && v.profile().medium.is_walk()
        }) else {
            return Ok(None);
        };
        let n = path.cells.len();
        let index = self.track.index.min(n);
        if index > 0 && path.links.contains_key(&(index - 1)) {
            return Ok(None);
        }
        let place = |k: usize| if k < n { v.at(path.cells[k]) } else { path.to };
        // The corridor is open up to the next link, or to the end.
        let stop = path.links.range(index..).next().map_or(n, |(&k, _)| k);
        if stop < n && dist(at, place(stop)) <= self.goal.acceptance {
            return Ok(None);
        }
        // How far along it the body has come. It never counts as further back than before.
        let first = index.saturating_sub(1);
        let feet = horizontal(at);
        let (mut off, mut leg, mut part, mut run) = (f32::MAX, first, 0., 0.);
        for k in first..stop {
            let a = horizontal(place(k));
            let edge = horizontal(place(k + 1)) - a;
            let length = edge.length();
            let t = if length > 0. { ((feet - a).dot(edge) / (length * length)).clamp(0., 1.) } else { 1. };
            let d = (feet - (a + edge * t)).length();
            if d < off - 0.0001 {
                (off, leg, part) = (d, k, t);
            }
            run += length;
            if run > 2. * look + off {
                break;
            }
        }
        if first == stop {
            (off, part) = (dist(at, place(stop)), 0.);
        }
        let on = |k: usize, t: f32| Vec3::from(place(k)).lerp(Vec3::from(place((k + 1).min(stop))), t).to_array();
        // A leg close by can be on the other side of a wall.
        if leg > first && !v.straight(at, on(leg, part))? {
            (leg, part) = (first, 0.);
        }
        let next = if first == stop { stop } else { (leg + 1).max(index).min(stop) };
        // Try the whole distance, then shorter ones.
        for share in [1., 0.6, 0.35, 0.15] {
            let (mut k, mut t, mut left) = (leg, part, look * share);
            while k < stop {
                let length = dist(place(k), place(k + 1));
                if (1. - t) * length > left {
                    t += left / length;
                    break;
                }
                left -= (1. - t) * length;
                (k, t) = (k + 1, 0.);
            }
            let to = if k < stop { on(k, t) } else { place(stop) };
            if v.straight(at, to)? {
                return Ok(Some(Aim { next, to, lost: false, end: stop == n && k >= stop }));
            }
        }
        let [x, z] = v.layer.grid.spacing;
        let to = place(next);
        let lost = off > x.max(z) + v.profile().radius && !v.straight(at, to)?;
        Ok(Some(Aim { next, to, lost, end: next == n }))
    }
    fn direct(
        &mut self,
        v: &View<'_>,
        at: Point,
        leave: Option<&cross::Leave>,
    ) -> Result<CharacterMove> {
        let profile = v.profile();
        let stationary = || profile.controller([0.; 3]);
        let aim = self.ahead(v, at)?;
        if aim.as_ref().is_some_and(|a| a.lost)
            || aim.is_none()
                && self.steer.loose > 0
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
        let mut threshold = (self.goal.speed / world::HZ as f32 * 0.26).clamp(0.002, 0.035);
        if self.goal.look_ahead > 0. {
            threshold = threshold.max(self.goal.acceptance);
        }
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
        if aim.is_none()
            && self.steer.loose > 0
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
        if let Some(aim) = &aim {
            self.track.index = aim.next;
            target = aim.to;
        }
        while aim.is_none() && self.track.index < path.cells.len() {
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
        let last = aim.map_or(self.track.index >= path.cells.len(), |a| a.end);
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
        let speed = self.goal.speed / world::HZ as f32;
        if volume {
            let d = (Vec3::from(target) - Vec3::from(at)).clamp_length_max(speed);
            return Ok(hop::controller(profile, d.to_array()));
        }
        let delta = horizontal(target) - horizontal(at);
        let d = delta.clamp_length_max(speed);
        Ok(profile.controller([d.x, 0., d.y]))
    }
    /// The next move, or nothing while a search is open.
    fn step(
        &mut self,
        v: &View<'_>,
        goal: &Goal,
        leave: Option<&cross::Leave>,
    ) -> Result<Option<CharacterMove>> {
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
                    if self.track.hop > world::HZ as u16 {
                        self.fail(Block::new("startBlocked", None, None));
                        return Ok(Some(p.controller([0.; 3])));
                    }
                    let mut fall = hop::fall(p, self.track.hop as u32);
                    fall.displacement[1] = fall.displacement[1].max(-h.distance);
                    return Ok(Some(fall));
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
                return Ok(Some(hop::fall(v.profile(), self.track.hop as u32)));
            }
        }
        if self.update_route(v, at, leave)? {
            return Ok(None);
        }
        self.direct(v, at, leave).map(Some)
    }
}

world::refill!(Agent { goal, track, route, search, board_offset, last, steer, spending });
world::refill!(Track {
    status, phase, link, next, navigation_revision, blocked, invalidated, expansions, total_expansions, plans,
    invalidations, index, points, stuck, hop, handoff
});
world::refill!(Steer { sent, stall, give, loose, pressed, crowded, neighbors, nearest, free });
world::refill!(Phase, Block, Spending, cross::Handoff);

/// The fewest followers worth more than one thread.
const STEERED: usize = if cfg!(debug_assertions) { 4 } else { 32 };
/// A follower in a tick.
struct Row<'a, 'b> {
    id: &'b str,
    goal: &'b Goal,
    state: &'b mut Agent,
    /// It had no state before this tick.
    fresh: bool,
    plan: Option<&'b mut coarse::Plan>,
    shared: Result<Arc<live::Shared<'a>>>,
    /// What it needs to go on with a search.
    open: Option<(View<'a>, Option<cross::Leave>)>,
    intent: Result<Option<CharacterMove>>,
}
impl<'a> Row<'a, '_> {
    /// All that one follower does without regard to the others.
    fn step(&mut self, mesh: &'a Mesh, t: &'a Terrain, physics: &'a Physics, frame: &Frame<'_>) -> Result<Option<CharacterMove>> {
        let (id, goal) = (self.id, self.goal);
        let shared = self.shared.as_ref().map_err(Clone::clone)?;
        let view = View::member(shared, mesh, t, physics, &goal.profile, id)?;
        let steered;
        let resolved;
        let goal = match (&mesh.tiled, &mut self.plan) {
            (Some(tiled), Some(plan)) => {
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
                let prior = (!self.fresh).then_some(&*self.state);
                let failed = prior.is_some_and(|a| a.track.status == "blocked" && !a.exhausted());
                let current = prior.map(|a| a.goal.to);
                steered = plan.steer(tiled, &view, goal, at, failed, current);
                &steered
            }
            _ if goal.cell.is_some() => return Err("navigate cell goals need a streamed world".into()),
            _ => goal,
        };
        if self.fresh {
            *self.state = Agent::new(goal);
        }
        let leave = frame.leave(goal.to_level.as_deref(), goal.exit, goal.to)?;
        let intent = self.state.step(&view, goal, leave.as_ref())?;
        if intent.is_none() {
            self.open = Some((view, leave));
        }
        Ok(intent)
    }
}
/// Only active goals and partially completed frontiers enter a snapshot.
/// Idle games pay no per-tick path cost and never serialize polygon data.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Agents {
    pub(super) tick: u32,
    spent: usize,
    queries: usize,
    pub(super) followers: Shared<Agent>,
    /// Coarse routes of followers in a streamed world.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    long: BTreeMap<String, coarse::Plan>,
    /// Where the mesh differs from the bake after a runtime rebake.
    #[serde(default, with = "rebake::whole", skip_serializing_if = "rebake::untouched")]
    pub(super) patch: Arc<rebake::Patch>,
    /// The last tick in which this state had columns rebuilt.
    #[serde(default, skip_serializing_if = "rebake::never")]
    pub(super) worked: u32,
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
        v["visited"] = json!(a.search.as_ref().map(|s| s.len()));
        v["blockers"] = json!(a.search.as_ref().map(|s| &s.blockers));
        Some(v)
    }
    /// Compressed physical waypoints for inspection, with the current
    /// corridor retained separately so callers can recheck live blockers.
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
                "target":a.goal.to,"index":a.track.index,"visited":a.search.as_ref().map(|s| s.len())})).collect::<Vec<_>>()});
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
        water: Option<&dyn world::plugin::services::WaterField>,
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
        others: Vec<Mover<'_>>,
        result: &mut BTreeMap<String, CharacterMove>,
    ) -> Result<()> {
        let hz = world::HZ as f32;
        // Goals, followers and results have the same names in the same order.
        let rows: Vec<_> = goals.iter().zip(self.followers.values()).zip(result.values()).collect();
        let mut movers = world::parallel::par_try_map_indexed(&rows, STEERED, |_, (((id, goal), state), intent)| {
            let profile = &mesh.layer(&goal.profile)?.profile;
            let [x, y, z] = state.last;
            let d = intent.displacement;
            let moved = physics
                .pose(id)
                .and_then(|p| p.movement.as_ref())
                .map_or([0.; 3], |m| m.displacement);
            Ok::<_, String>(Mover {
                id: id.as_str(),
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
            })
        })?;
        if !movers.iter().any(|m| m.steer) {
            for state in self.followers.values_mut() {
                state.steer = Steer {
                    sent: state.steer.sent,
                    ..Default::default()
                };
            }
            return Ok(());
        }
        movers.extend(others);
        let near = avoid::Grid::new(&movers, mesh.config.avoidance.range);
        let mut rows = goals
            .values()
            .zip(self.followers.values_mut())
            .zip(result.values_mut())
            .map(|((goal, state), intent)| Ok((mesh.layer(&goal.profile)?, goal, state, intent)))
            .collect::<Result<Vec<_>>>()?;
        world::parallel::par_for_each_mut(&mut rows, STEERED, |i, (layer, goal, state, intent)| {
            let moved = movers[i].velocity.length() / hz;
            if !movers[i].steer {
                let d = intent.displacement;
                state.steer = Steer {
                    sent: [d[0], d[2]],
                    ..Default::default()
                };
                return;
            }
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
            let mut out = avoid::solve(i, &movers, &near, &mesh.config.avoidance, goal.speed, bound);
            if out.pressed && state.steer.loose == 0 {
                out = avoid::solve(i, &movers, &near, &mesh.config.avoidance, goal.speed, &allowed);
            }
            state.steer.settle(&out, moved, movers[i].wish.length() / hz);
            state.steer.nearest = out.nearest.map(|j| movers[j].id.to_string());
            let step = out.velocity / hz;
            state.steer.sent = [step.x, step.y];
            if out.pressed {
                intent.displacement[0] = step.x;
                intent.displacement[2] = step.y;
            }
        });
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
        water: Option<&dyn world::plugin::services::WaterField>,
    ) -> Result<BTreeMap<String, CharacterMove>> {
        self.begin(tick);
        self.sync(mesh, t, physics, water)?;
        let live = self.current(mesh);
        let mesh = live.as_deref().unwrap_or(mesh);
        let _ = MAX_FOLLOWERS;
        let same = self.followers.keys().eq(goals.keys());
        if !same {
            self.followers.retain(|key, _| goals.contains_key(key));
        }
        self.long.retain(|key, _| goals.contains_key(key));
        if goals.is_empty() {
            return Ok(BTreeMap::new());
        }
        let start = tick as usize % goals.len();
        let steering = mesh.config.avoidance.enabled;
        // Followers that are under way resolve each other by steering. One
        // that has stopped is an obstacle again and routes plan around it.
        let mut crowds = BTreeMap::new();
        let mut others = vec![];
        let mut mobile = BTreeSet::new();
        if steering {
            mobile = goals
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
                .map(String::as_str)
                .collect();
            // A round body under way is steered around like a peer. Once it
            // rests, it blocks cells and the planner routes around it.
            let mut own = goals.keys().peekable();
            for (id, body, pose) in physics.bodies() {
                while own.next_if(|v| v.as_str() < id).is_some() {}
                if own.peek().is_none_or(|v| *v != id)
                    && let Some(other) = Mover::other(mesh, id, body, pose)
                {
                    if other.velocity.length_squared() > 0.0025 {
                        mobile.insert(id);
                    }
                    others.push(other);
                }
            }
        }
        let known: Vec<_> = goals.keys().map(|id| same || self.followers.contains_key(id)).collect();
        for ((id, goal), _) in goals.iter().zip(&known).filter(|(_, known)| !**known) {
            self.followers.insert(id.clone(), Agent::new(goal));
        }
        if mesh.tiled.is_some() {
            for id in goals.keys().filter(|id| !self.long.contains_key(*id)).collect::<Vec<_>>() {
                self.long.insert(id.clone(), Default::default());
            }
        }
        // Goals, followers and plans have the same names in the same order.
        let mut plans = mesh.tiled.is_some().then(|| self.long.values_mut());
        let mut rows: Vec<_> = goals
            .iter()
            .zip(self.followers.values_mut())
            .zip(known)
            .map(|(((id, goal), state), known)| Row {
                id,
                goal,
                state,
                fresh: !known,
                plan: plans.as_mut().and_then(Iterator::next),
                shared: goal.validate().and_then(|()| {
                    if let Some(shared) = crowds.get(&goal.profile) {
                        return Ok(Arc::clone(shared));
                    }
                    let shared = View::crowd(mesh, physics, &goal.profile, &mobile)?;
                    crowds.insert(goal.profile.clone(), shared.clone());
                    Ok(shared)
                }),
                open: None,
                intent: Ok(None),
            })
            .collect();
        rows.rotate_left(start);
        world::parallel::par_for_each_mut(&mut rows, STEERED, |_, row| row.intent = row.step(mesh, t, physics, frame));
        for row in &mut rows {
            if let Some((view, leave)) = row.open.take() {
                let budget = mesh.config.expansions_per_tick.saturating_sub(self.spent);
                row.intent = row.state.search(&view, budget, leave.as_ref()).map(Some);
                self.spent += row.state.track.expansions;
            }
            if let Err(e) = &row.intent {
                return Err(e.clone());
            }
        }
        rows.rotate_right(start);
        let mut result: BTreeMap<_, _> =
            rows.into_iter().map(|row| (row.id.to_string(), row.intent.ok().flatten().expect("a move"))).collect();
        if steering {
            self.steer(mesh, physics, goals, others, &mut result)?;
        }
        Ok(result)
    }
}
