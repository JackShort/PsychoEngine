//! Incremental A* with integer costs and explicit, ordered ties. The same
//! state can be snapshotted mid-search or run once as a read-only query.
use super::*;
use std::collections::HashMap;
use live::{Block, View};

pub(super) trait RequestExt {
    fn start(&self, p: &Profile, physics: &Physics) -> Result<Point>;
}
impl RequestExt for Request {
    fn start(&self, p: &Profile, physics: &Physics) -> Result<Point> {
        let a = match (&self.actor, self.from) {
            (Some(actor), None) => p.check_actor(physics, actor)?,
            (None, Some(point)) => point,
            _ => return Err("choose one navigation start: actor or from".into()),
        };
        if !finite(a) || !finite(self.to) {
            return Err("navigation uses finite [x,y,z] feet within ±100000 metres".into());
        }
        Ok(a)
    }
}

pub(super) trait TicketExt {
    fn path(&self, v: &View<'_>) -> Vec<Point>;
    fn inspect(&self, v: &View<'_>, cost: u32) -> Value;
    fn polygons(&self, v: &View<'_>) -> Vec<u32>;
    fn verify(&self, v: &View<'_>, start: usize) -> Result<Option<(usize, Block)>>;
}
impl TicketExt for Ticket {
    fn path(&self, v: &View<'_>) -> Vec<Point> {
        let mut path = vec![];
        for (i, &n) in self.cells.iter().enumerate() {
            let loc = v.at(n);
            if i > 0
                && i + 1 < self.cells.len()
                && !self.links.contains_key(&(i - 1))
                && !self.links.contains_key(&i)
            {
                let prev = Vec3::from(v.at(self.cells[i - 1]));
                let cur = Vec3::from(loc);
                let next = Vec3::from(v.at(self.cells[i + 1]));
                if ((cur - prev) - (next - cur)).length_squared() < 0.00001 {
                    continue;
                }
            }
            path.push(loc)
        }
        if path.last().is_some_and(|p| dist(*p, self.to) > 0.002) {
            path.push(self.to)
        }
        path
    }
    fn inspect(&self, v: &View<'_>, cost: u32) -> Value {
        let via=self.links.iter().map(|(&i,&n)|{
            let l=v.link_at(n);
            let reverse=v.layer.links[n as usize].as_ref().is_ok_and(|p|p[0]!=self.cells[i]);
            json!({"index":i,"id":l.id,"kind":l.kind,"body":l.body,"reverse":reverse,"ride":l.ride})
        }).collect::<Vec<_>>();
        json!({"status":"ready","reachable":true,"path":self.path(v),
            "via":via,"ticket":self,"cost":cost as f32/1000.})
    }
    /// The polygons that it crosses, as `navigation.inspect` numbers them.
    fn polygons(&self, v: &View<'_>) -> Vec<u32> {
        let mut polygons: Vec<_> = self.cells.iter().map(|&c| v.layer.poly_of(c)).collect();
        polygons.dedup();
        polygons
    }
    /// Validate all supplied IDs and edges before using a public ticket.
    fn verify(&self, v: &View<'_>, start: usize) -> Result<Option<(usize, Block)>> {
        if self.mesh_revision != v.mesh.revision {
            return Ok(Some((0, Block::new("meshChanged", None, None))));
        }
        if self.cells.is_empty()
            || self.cells.len() > MAX_ROUTE
            || start >= self.cells.len()
            || !finite(self.to)
            || self
                .cells
                .iter()
                .any(|&c| c as usize >= v.layer.len())
            || self.links.keys().any(|&i| i >= self.cells.len() - 1)
            || v.layer.pick(self.to) != self.cells.last().copied()
        {
            return Err("invalid navigation ticket bounds or destination".into());
        }
        let first = v.at(self.cells[start]);
        if let Some(hit) = v.blocked(first, first, None)? {
            return Ok(Some((start, hit)));
        }
        for (i, pair) in self.cells.windows(2).enumerate().skip(start) {
            let link = self.links.get(&i).copied();
            let Some(edge) = v.layer.edges(pair[0]).find(|e| e.to == pair[1] && e.link == link) else {
                return Err(format!("invalid navigation edge at corridor index {i}"));
            };
            if let Some(hit) = v.edge(pair[0], &edge)? {
                return Ok(Some((i, hit)));
            }
        }
        let n = self.cells.len() - 1;
        Ok(v.blocked(v.at(self.cells[n]), self.to, None)?
            .map(|b| (n, b)))
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
struct Label {
    cost: u32,
    parent: Cell,
    link: Option<u16>,
    closed: bool,
}
/// The cells a search has seen. They are only looked up, tens of thousands of times in a tick, so
/// they are kept in no order. A snapshot lists them by cell.
#[derive(Clone, Debug, Default, PartialEq)]
struct Labels(HashMap<Cell, Label, std::hash::BuildHasherDefault<CellHasher>>);
impl std::ops::Deref for Labels {
    type Target = HashMap<Cell, Label, std::hash::BuildHasherDefault<CellHasher>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for Labels {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Serialize for Labels {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.iter().collect::<BTreeMap<_, _>>().serialize(s)
    }
}
impl<'de> Deserialize<'de> for Labels {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(Self(BTreeMap::deserialize(d)?.into_iter().collect()))
    }
}
/// Cells are small numbers that lie close together, and no one chooses them to collide.
#[derive(Clone, Copy, Debug, Default)]
struct CellHasher(u64);
impl std::hash::Hasher for CellHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u32(b.into());
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(n)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn finish(&self) -> u64 {
        // A table takes the place from the low bits, which a product mixes least.
        self.0 ^ self.0 >> 32
    }
}
type Rank = (u32, u32, Cell);
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Search {
    pub start: Cell,
    /// The cell the body stood in, when its own cell was covered and the
    /// search had to start from a neighbour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stood: Option<Cell>,
    pub end: Cell,
    started_on: String,
    // The joined mesh numbers spans across all resident tiles. This key is
    // independent of the moving obstacles included in `started_on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tiled_revision: Option<String>,
    open: BTreeSet<Rank>,
    labels: Labels,
    pub expansions: usize,
    pub blockers: Vec<Block>,
    /// Set while the route leaves the loaded level for another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    leave: Option<cross::Leaving>,
    /// Where the route ends in place of a goal that can't be reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<Point>,
    /// Whether it may end elsewhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    partial: bool,
}
pub(super) enum Outcome {
    Pending,
    Ready(Ticket, u32),
    Failed(Block),
}

impl Search {
    pub(super) fn matches_tiles(&self, mesh: &Mesh) -> bool {
        self.tiled_revision.as_ref() == mesh.tiled.as_ref().map(|_| &mesh.revision)
    }
    // Floor Euclidean lengths to account for the rounding of individual
    // edges to millimetres, including the smallest allowed cell spacing.
    fn left(v: &View<'_>, n: Cell, aim: Point) -> u32 {
        graph::mm(v.at(n), aim) * 99 / 100
    }
    fn rank(cost: u32, left: u32, n: Cell) -> Rank {
        (cost.saturating_add(left), left, n)
    }
    /// What the estimate measures to: the end cell, or a point off the mesh.
    fn aim(&self, v: &View<'_>) -> Point {
        self.leave.as_ref().map_or_else(|| v.at(self.end), |l| l.toward)
    }
    pub fn new(v: &View<'_>, from: Point, to: Point) -> Result<std::result::Result<Self, Block>> {
        Self::begin(v, from, Some(to), None)
    }
    /// The same, or a route to the place nearest to the goal that the body can reach.
    pub fn toward(v: &View<'_>, from: Point, to: Point) -> Result<std::result::Result<Self, Block>> {
        let free = match v.layer.pick(to) {
            Some(end) => v.blocked(v.at(end), to, None)?.is_none(),
            None => false,
        };
        let near = match free {
            true => None,
            false => v.beside(from, to)?.map(|n| v.at(n)),
        };
        let mut begun = Self::begin(v, from, Some(near.unwrap_or(to)), None)?;
        if let Ok(s) = &mut begun {
            s.near = near;
            s.partial = true;
        }
        Ok(begun)
    }
    /// A route to the best cell on an open side of the navigation bounds.
    pub fn leave(
        v: &View<'_>,
        from: Point,
        toward: Point,
        open: [bool; 4],
        half: Option<f32>,
    ) -> Result<std::result::Result<Self, Block>> {
        if open == [false; 4] {
            return Ok(Err(Block::new("noExit", None, None)));
        }
        let leave = cross::Leaving { toward, open, half, best: None };
        Self::begin(v, from, None, Some(leave))
    }
    // Near the side of a riser a grounded body and an elevated sample
    // can share a grid column. Rejoin the nearest continuous floor in the
    // direction of the body, only if the actual capsule can get there
    // without crossing a gap, a wall or a reserved portal.
    fn recover_start(v: &View<'_>, from: Point, start: Cell) -> Result<Option<Cell>> {
        let p = v.profile();
        let cell = v.layer.span(start);
        let mut filter = p.filter(v.actor.as_deref());
        filter.terrain = p.terrain;
        // Like the ordinary corridor tests, let local avoidance resolve
        // other moving agents. A body in motion is never a floor sample.
        filter.limit = v.physics.len() + 1;
        let fixed = |h: &Hit| {
            h.id == GROUND_ID
                || v.physics
                    .body(&h.id)
                    .is_some_and(|b| b.kind == BodyKind::Static)
        };
        let mut best = None::<(f32, Cell)>;
        for (x, z) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let Some(column) = v.layer.grid.offset(cell.column, x, z) else {
                continue;
            };
            for n in v.layer.column(column) {
                let next = v.at(n);
                let distance = dist(from, next);
                // Compare the source with the supporting plane at that point,
                // rather than requiring a level landing on a continuous grade.
                let normal = Vec3::from(v.layer.span(n).normal);
                let delta = Vec3::from(next) - Vec3::from(from);
                if delta.dot(normal).abs() > 0.004 * normal.y
                    || distance >= dist(cell.at, next)
                    || best.is_some_and(|b| (distance, n) >= b)
                    || v.mesh
                        .config
                        .links
                        .iter()
                        .any(|l| !l.kind.hop() && l.crosses(from, next, p.radius))
                {
                    continue;
                }
                let query = PhysicsQuery::Sweep {
                    shape: Shape::Capsule {
                        radius: p.radius,
                        half_height: p.height * 0.5 - p.radius,
                    },
                    translation: [from[0], from[1] + p.height * 0.5 + 0.003, from[2]],
                    rotation: UNIT,
                    displacement: delta.to_array(),
                    filter: filter.clone(),
                };
                if v.physics.query(v.terrain, &query)?.iter().any(fixed) || v.wedged(from, next)? {
                    continue;
                }
                let samples = (distance / 0.32).ceil().clamp(2., 20.) as usize;
                let offset = p.radius * (1. / normal.y - 1.);
                let mut supported = true;
                for i in 1..samples {
                    let point = Vec3::from(from).lerp(Vec3::from(next), i as f32 / samples as f32);
                    let ray = PhysicsQuery::Ray {
                        origin: [point.x, point.y + 0.01 - offset, point.z],
                        direction: [0., -1., 0.],
                        distance: 0.02,
                        filter: filter.clone(),
                    };
                    if v.physics
                        .query(v.terrain, &ray)?
                        .into_iter()
                        .find(fixed)
                        .is_none_or(|h| h.normal[1] < p.floor_normal())
                    {
                        supported = false;
                        break;
                    }
                }
                if supported {
                    best = Some((distance, n))
                }
            }
        }
        Ok(best.map(|(_, n)| n))
    }
    fn begin(
        v: &View<'_>,
        from: Point,
        to: Option<Point>,
        leave: Option<cross::Leaving>,
    ) -> Result<std::result::Result<Self, Block>> {
        let Some(mut start) = v.layer.pick(from) else {
            return Ok(Err(Block::new("startOffMesh", None, None)));
        };
        let mut stood = None;
        if v.actor.is_some()
            && v.profile().medium.is_walk()
            && v.layer.span(start).normal[1] >= 0.99999
            && v.at(start)[1] > from[1] + v.profile().step_height + 0.004
        {
            let Some(next) = Self::recover_start(v, from, start)? else {
                return Ok(Err(Block::new("startBlocked", None, None)));
            };
            stood = Some(start);
            start = next;
        }
        let end = match to {
            Some(to) => match v.layer.pick(to) {
                Some(end) => Some(end),
                None => return Ok(Err(Block::new("targetOffMesh", None, None))),
            },
            None => None,
        };
        if let Some(mut hit) = v.blocked(from, v.at(start), None)?
            && v.wedged(from, v.at(start))?
        {
            // A resting body covers the centre of this cell. Leave through
            // the nearest neighbour that can be reached from here.
            let mut way = None::<(f32, Cell)>;
            for e in v.layer.edges(start) {
                let d = dist(from, v.at(e.to));
                if e.link.is_none()
                    && way.is_none_or(|(best, n)| d < best || d == best && e.to < n)
                    && !v.wedged(from, v.at(e.to))?
                {
                    way = Some((d, e.to));
                }
            }
            let Some((_, next)) = way else {
                hit.reason = "startBlocked".into();
                return Ok(Err(hit));
            };
            stood = Some(start);
            start = next;
        }
        if let (Some(end), Some(to)) = (end, to)
            && let Some(mut hit) = v.blocked(v.at(end), to, None)?
        {
            hit.reason = "targetBlocked".into();
            return Ok(Err(hit));
        }
        let aim = leave.as_ref().map_or_else(|| v.at(end.unwrap_or(start)), |l| l.toward);
        let initial = Label {
            cost: 0,
            parent: start,
            link: None,
            closed: false,
        };
        Ok(Ok(Self {
            start,
            stood,
            // A route that leaves has no end until an exit is chosen.
            end: end.unwrap_or(start),
            started_on: v.revision.clone(),
            tiled_revision: v.mesh.tiled.as_ref().map(|_| v.mesh.revision.clone()),
            expansions: 0,
            blockers: vec![],
            labels: Labels([(start, initial)].into_iter().collect()),
            open: BTreeSet::from([Self::rank(0, Self::left(v, start, aim), start)]),
            leave,
            near: None,
            partial: false,
        }))
    }
    fn trace(&self, v: &View<'_>, profile: &str, to: Point) -> Result<Outcome> {
        let mut cells = vec![];
        let mut tags = vec![];
        let mut n = self.end;
        loop {
            if cells.len() >= MAX_ROUTE {
                return Ok(Outcome::Failed(Block::new("routeLimit", None, None)));
            }
            cells.push(n);
            if n == self.start {
                break;
            }
            let Some(step) = self.labels.get(&n) else {
                return Err("invalid navigation predecessor".into());
            };
            if let Some(link) = step.link {
                tags.push((cells.len(), link))
            }
            n = step.parent;
        }
        cells.reverse();
        let links = tags
            .into_iter()
            .map(|(i, l)| (cells.len() - 1 - i, l))
            .collect();
        let result = Ticket {
            mesh_revision: v.mesh.revision.clone(),
            navigation_revision: v.revision.clone(),
            profile: profile.into(),
            actor: v.actor.clone(),
            cells,
            links,
            to,
        };
        if let Some((_, mut hit)) = result.verify(v, 0)? {
            hit.reason = "changedDuringSearch".into();
            return Ok(Outcome::Failed(hit));
        }
        Ok(Outcome::Ready(result, self.labels[&self.end].cost))
    }
    pub fn advance(
        &mut self,
        v: &View<'_>,
        profile: &str,
        to: Point,
        budget: usize,
        capacity: usize,
    ) -> Result<Outcome> {
        // The heuristic dereferences the end before the first expansion.
        if self.end as usize >= v.layer.len() {
            return Err("navigation search belongs to another bake".into());
        }
        let aim = self.aim(v);
        for _ in 0..budget {
            // No cell still open can be a cheaper exit than the best one.
            if let Some((total, cell)) = self.leave.as_ref().and_then(|l| l.best)
                && self.open.first().is_none_or(|r| r.0 >= total)
            {
                self.end = cell;
                return self.trace(v, profile, v.at(cell));
            }
            let Some((_, _, n)) = self.open.pop_first() else {
                break;
            };
            let Some(current) = self.labels.get_mut(&n) else {
                return Err("invalid navigation frontier".into());
            };
            if n as usize >= v.layer.len() {
                return Err("navigation search belongs to another bake".into());
            }
            current.closed = true;
            self.expansions += 1;
            let cost = current.cost;
            if let Some(leave) = &mut self.leave {
                if leave.offer(v.layer, n, cost) {
                    continue;
                }
            } else if n == self.end {
                return self.trace(v, profile, to);
            }
            let mut steps = v.layer.edges(n);
            let mut prior = None;
            while let Some(edge) = steps.next_to(|to| {
                prior = self.labels.get(&to).copied();
                // No step makes a way shorter.
                prior.is_none_or(|x| !x.closed && x.cost > cost)
            }) {
                let Some(next) = cost.checked_add(edge.cost) else {
                    continue;
                };
                if prior.is_some_and(|x| x.cost <= next) {
                    continue;
                }
                if let Some(hit) = v.edge(n, &edge)? {
                    if self.blockers.len() < 16 && !self.blockers.contains(&hit) {
                        self.blockers.push(hit)
                    }
                    continue;
                }
                let left = Self::left(v, edge.to, aim);
                if let Some(old) = prior {
                    self.open.remove(&Self::rank(old.cost, left, edge.to));
                } else if self.labels.len() >= capacity {
                    return Ok(Outcome::Failed(Block::new("frontierLimit", None, None)));
                }
                self.labels.insert(
                    edge.to,
                    Label {
                        cost: next,
                        parent: n,
                        link: edge.link,
                        closed: false,
                    },
                );
                self.open.insert(Self::rank(next, left, edge.to));
            }
        }
        if self.open.is_empty()
            && let Some((_, cell)) = self.leave.as_ref().and_then(|l| l.best)
        {
            self.end = cell;
            return self.trace(v, profile, v.at(cell));
        }
        if self.open.is_empty() && self.partial && self.started_on == v.revision {
            // Everything the body can get to has been seen. Take what is closest to the goal.
            let goal = Vec3::from(aim);
            let far = |n: Cell| (Vec3::from(v.at(n)) - goal).length_squared();
            let nearest = self
                .labels
                .iter()
                .min_by(|a, b| far(*a.0).total_cmp(&far(*b.0)).then(a.1.cost.cmp(&b.1.cost)).then(a.0.cmp(b.0)));
            if let Some((&cell, _)) = nearest {
                self.end = cell;
                self.near = Some(v.at(cell));
                return self.trace(v, profile, v.at(cell));
            }
        }
        if self.open.is_empty() {
            // A dynamic gate may have opened behind the frontier while the
            // bounded search was busy elsewhere. Retry once on this overlay.
            // A continuously moving world still gets bounded progress since
            // valid completed paths are checked, not discarded pre-emptively.
            let mut block = self
                .blockers
                .first()
                .cloned()
                .unwrap_or_else(|| Block::new("disconnected", None, None));
            let reason = if self.started_on != v.revision {
                "changedDuringSearch"
            } else if self.leave.is_some() {
                "noExit"
            } else {
                "disconnected"
            };
            block.reason = reason.into();
            Ok(Outcome::Failed(block))
        } else {
            Ok(Outcome::Pending)
        }
    }
    /// Whether an advance without budget would leave it as it is.
    pub fn waits(&self, v: &View<'_>) -> bool {
        (self.end as usize) < v.layer.len() && !self.open.is_empty()
    }
    pub fn len(&self) -> usize {
        self.labels.len()
    }
    /// Whether a repair of these cells could change what was explored.
    pub fn touches(&self, cells: &BTreeSet<Cell>) -> bool {
        cells.contains(&self.end) || self.labels.keys().any(|c| cells.contains(c))
    }
}

impl Mesh {
    /// Bounded read-only plan. The gameplay navigate intent retains a
    /// frontier across ticks. A read-only plan reports exhaustion directly.
    pub fn route(&self, t: &Terrain, p: &Physics, r: &Request, available: usize) -> Result<Value> {
        self.route_in(t, p, r, available, &Frame::default())
    }
    /// The same plan for a level that sits among others. A destination in
    /// another level gives the part of the route inside this one.
    pub fn route_in(
        &self,
        t: &Terrain,
        p: &Physics,
        r: &Request,
        available: usize,
        frame: &Frame<'_>,
    ) -> Result<Value> {
        if r.budget.is_some_and(|n| !(1..=MAX_EXPANSIONS).contains(&n)) {
            return Err(format!("navigation budget 1–{MAX_EXPANSIONS} expansions"));
        }
        let budget = available
            .min(r.budget.unwrap_or(MAX_EXPANSIONS))
            .min(MAX_EXPANSIONS);
        let v = View::new(self, t, p, &r.profile, r.actor.as_deref())?;
        let start = r.start(v.profile(), p)?;
        let mut expansions = 0;
        let mut visited = 0;
        let mut blockers = vec![];
        let leave = frame.leave(r.to_level.as_deref(), r.exit, r.to)?;
        let begun = match &leave {
            Some(leave) => leave.search(&v, start)?,
            None => Search::new(&v, start, r.to)?,
        };
        let to = r.exit.filter(|_| leave.is_some()).unwrap_or(r.to);
        let result = match begun {
            Err(reason) => Outcome::Failed(reason),
            Ok(mut search) => {
                let out = search.advance(&v, &r.profile, to, budget, MAX_EXPANSIONS)?;
                expansions = search.expansions;
                visited = search.len();
                blockers = search.blockers;
                out
            }
        };
        let mut value = match result {
            Outcome::Pending => {
                json!({"status":"budget","reachable":null,"reason":EXHAUSTED})
            }
            Outcome::Failed(hit) => {
                json!({"status":"blocked","reachable":false,"reason":hit.reason,"blocked":hit})
            }
            Outcome::Ready(ticket, cost) => {
                let mut out = ticket.inspect(&v, cost);
                if r.polygons {
                    out["polygons"] = json!(ticket.polygons(&v));
                }
                if let Some(leave) = &leave {
                    // The rest of the way is in a level that is not loaded.
                    out["partial"] = json!(true);
                    out["handoff"] = json!(leave.handoff(v.layer, ticket.to));
                }
                out
            }
        };
        let info = json!({"from":start,"to":r.to,"budget":budget,"expansions":expansions,"visited":visited,
            "blockers":blockers,"meshRevision":self.revision,"navigationRevision":v.revision,
            "profile":r.profile,"actor":r.actor,"units":"m","controllerVerified":false});
        if let Some(level) = &r.to_level {
            value["toLevel"] = json!(level)
        }
        value
            .as_object_mut()
            .unwrap()
            .extend(info.as_object().unwrap().clone());
        Ok(value)
    }
    pub fn check(&self, t: &Terrain, p: &Physics, r: &Check) -> Result<Value> {
        let ticket = &r.ticket;
        if ticket.mesh_revision != self.revision {
            return Ok(
                json!({"valid":false,"changed":true,"reason":"meshChanged","meshRevision":self.revision}),
            );
        }
        let v = View::new(self, t, p, &ticket.profile, ticket.actor.as_deref())?;
        let hit = ticket.verify(&v, r.from_index)?;
        Ok(
            json!({"valid":hit.is_none(),"changed":v.revision!=ticket.navigation_revision,
          "navigationRevision":v.revision,"meshRevision":self.revision,"fromIndex":r.from_index,
          "invalidatedAt":hit.as_ref().map(|a|a.0),"reason":hit.as_ref().map(|a|&a.1.reason),
          "blocked":hit.as_ref().map(|a|&a.1)}),
        )
    }
}

/// Read-only shared navigation overlay for batched scored-point queries.
/// Builds one live blocker broad-phase index per query and runs bounded A*.
pub(crate) struct NavProbe<'a> {
    view: View<'a>,
    profile: String,
    start: Point,
}
impl<'a> NavProbe<'a> {
    pub(crate) fn new(
        mesh: &'a Mesh,
        terrain: &'a Terrain,
        physics: &'a Physics,
        profile: &str,
        actor: Option<&str>,
        from: Option<Point>,
    ) -> Result<Self> {
        let layer = mesh.layer(profile)?;
        let (nav_actor, start) = match (actor, from) {
            (Some(id), None) => {
                if let Ok(feet) = layer.profile.check_actor(physics, id) {
                    (Some(id), feet)
                } else if let Some(pose) = physics.pose(id) {
                    (None, pose.translation)
                } else {
                    return Err(format!("unknown navigation start actor {id}"));
                }
            }
            (Some(id), Some(pt)) => {
                let checked = layer.profile.check_actor(physics, id).is_ok().then_some(id);
                (checked, pt)
            }
            (None, Some(pt)) => (None, pt),
            (None, None) => return Err("reachable/pathCost requires an actor or origin".into()),
        };
        if !finite(start) {
            return Err("navigation start outside ±100000 m".into());
        }
        let view = View::new(mesh, terrain, physics, profile, nav_actor)?;
        Ok(Self {
            view,
            profile: profile.to_owned(),
            start,
        })
    }
    /// Returns `(Some(cost_metres), expansions, false)` if reachable,
    /// `(None, expansions, false)` if disconnected/blocked/off-mesh, or
    /// `(None, expansions, true)` if the remaining budget ran out.
    pub(crate) fn path_cost(
        &self,
        to: Point,
        budget: usize,
    ) -> Result<(Option<f32>, usize, bool)> {
        if !finite(to) {
            return Ok((None, 0, false));
        }
        let Ok(mut search) = Search::new(&self.view, self.start, to)? else {
            return Ok((None, 0, false));
        };
        if budget == 0 {
            return Ok((None, 0, true));
        }
        let out = search.advance(&self.view, &self.profile, to, budget, MAX_EXPANSIONS)?;
        let expansions = search.expansions;
        match out {
            Outcome::Ready(_, cost_mm) => Ok((Some(cost_mm as f32 / 1000.), expansions, false)),
            Outcome::Failed(_) => Ok((None, expansions, false)),
            Outcome::Pending => Ok((None, expansions, true)),
        }
    }
}
