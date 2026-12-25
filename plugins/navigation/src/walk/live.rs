//! A query-local overlay never alters the immutable polygon bake. Rechecking
//! a ticket tests only its remaining corridor, so an obstacle elsewhere can
//! change the world revision without discarding a valid route.
use super::*;
use bake::Layer;
use graph::Edge;
use world::shared::Along;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Block {
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}
impl Block {
    pub fn new(reason: &str, body: Option<&str>, link: Option<&Link>) -> Self {
        Self {
            reason: reason.into(),
            body: body.map(str::to_string),
            link: link.map(|l| l.id.clone()),
        }
    }
}

/// The broad phase over live blockers is shared by every follower of one
/// profile in a tick. A view adds the querying actor and its own revision.
pub(super) struct Shared<'a> {
    index: QueryIndex<'a>,
    /// The same bodies with those of the bake, once something hangs low over
    /// a step and the character controller has to try it.
    whole: std::sync::OnceLock<QueryIndex<'a>>,
    /// The columns from which a step could meet one of them, a bit each.
    near: std::sync::OnceLock<Vec<u64>>,
    /// The ids of the live blockers, in order.
    pub moved: Vec<String>,
    marks: Vec<Mark>,
    /// Of all of them together.
    sum: Mark,
    /// Of the mesh and the profile.
    head: [u8; 32],
}
/// The hash of a blocker where it stands. The marks of a set of blockers are added up, so the mark
/// of all but one takes one subtraction, and one that moves changes nothing but its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Mark([u64; 4]);
impl Mark {
    fn new(id: &str, at: Point, turn: [f32; 4]) -> Self {
        let mut text = Vec::with_capacity(28 + id.len());
        text.extend(at.iter().chain(&turn).flat_map(|v| v.to_bits().to_le_bytes()));
        text.extend(id.as_bytes());
        let hash = *blake3::hash(&text).as_bytes();
        Self(std::array::from_fn(|k| u64::from_le_bytes(std::array::from_fn(|b| hash[k * 8 + b]))))
    }
    fn plus(self, o: Self) -> Self {
        Self(std::array::from_fn(|k| self.0[k].wrapping_add(o.0[k])))
    }
    fn minus(self, o: Self) -> Self {
        Self(std::array::from_fn(|k| self.0[k].wrapping_sub(o.0[k])))
    }
}
/// How many cells around a goal are looked at for a free one.
const BESIDE: i32 = 64;
pub(super) struct View<'a> {
    pub mesh: &'a Mesh,
    pub terrain: &'a Terrain,
    pub physics: &'a Physics,
    pub layer: &'a Layer,
    pub actor: Option<String>,
    pub revision: String,
    shared: Arc<Shared<'a>>,
    ignore: Option<String>,
}
impl<'a> Shared<'a> {
    fn collect(
        mesh: &'a Mesh,
        physics: &'a Physics,
        name: &str,
        actor: Option<&str>,
        skip: &BTreeSet<&str>,
    ) -> Result<Self> {
        let profile = &mesh.layer(name)?.profile;
        View::validate_static(mesh, physics)?;
        let is_live_static = |id: &str| {
            mesh.config.blockers.iter().any(|b| b == id)
                || mesh.config.links.iter().any(|l| l.body.as_deref() == Some(id))
        };
        let mut fixed = Along::new(&mesh.fixed);
        let mut include = |id: &str, b: &world::Body| {
            let baked_static = if mesh.tiled.is_some() {
                b.kind == BodyKind::Static && !is_live_static(id)
            } else {
                fixed.get(id).is_some()
            };
            !baked_static
                && Some(id) != actor
                && !skip.contains(id)
                && !b.sensor
                && b.mask & profile.layer != 0
                && b.layer & profile.mask != 0
        };
        let (mut moved, mut marks) = (vec![], vec![]);
        for (id, body, p) in physics.bodies() {
            if include(id, body) && p.enabled {
                moved.push(id.to_string());
                marks.push(Mark::new(id, p.translation, p.rotation));
            }
        }
        // The index sees the bodies in the same order.
        let next = std::cell::Cell::new(0);
        let index = physics.query_index_where(|id, _, _| {
            let found = moved.get(next.get()).is_some_and(|v| v == id);
            next.set(next.get() + usize::from(found));
            found
        });
        Ok(Self {
            index,
            whole: Default::default(),
            near: Default::default(),
            moved,
            sum: marks.iter().copied().fold(Mark::default(), Mark::plus),
            marks,
            head: *blake3::hash(&serde_json::to_vec(&(&mesh.revision, name)).expect("serializable state")).as_bytes(),
        })
    }
    /// Whether something live stands so close to a column that a step out of it, to any of its
    /// neighbours, could meet it. A search asks this of thousands of columns in the open.
    fn near(&self, layer: &Layer, physics: &Physics, column: usize) -> bool {
        let bits = self.near.get_or_init(|| {
            let (grid, p) = (&layer.grid, &layer.profile);
            let mut bits = vec![0u64; (grid.width * grid.height).div_ceil(64)];
            // On a step the body is tested up to its radius before the lower floor.
            let reach = 2. * p.radius + p.padding + Vec2::from(grid.spacing).length() + 0.05;
            for id in &self.moved {
                let Some((lo, hi)) = physics.bounds(id) else {
                    bits.fill(u64::MAX);
                    break;
                };
                let span = |axis: usize, k: usize, count: usize| {
                    let at = |v: f32| ((v - grid.bounds[k]) / grid.spacing[k]).floor() as i64;
                    let (a, b) = (at(lo[axis] - reach), at(hi[axis] + reach));
                    a.max(0) as usize..(b + 1).clamp(0, count as i64) as usize
                };
                let columns = span(0, 0, grid.width);
                for row in span(2, 1, grid.height) {
                    for i in columns.clone().map(|c| row * grid.width + c) {
                        bits[i / 64] |= 1 << (i % 64);
                    }
                }
            }
            bits
        });
        bits.get(column / 64).is_none_or(|b| b >> (column % 64) & 1 == 1)
    }
    /// What the world is for an actor: the mesh, the profile and all live blockers but the actor
    /// itself. So it is no change for a follower that it moves, or comes to rest.
    fn revision(&self, actor: Option<&str>) -> String {
        let own = actor.and_then(|id| self.moved.binary_search_by(|v| v.as_str().cmp(id)).ok());
        let others = own.map_or(self.sum, |k| self.sum.minus(self.marks[k]));
        let mut text = self.head.to_vec();
        text.extend(others.0.iter().flat_map(|v| v.to_le_bytes()));
        text.extend(actor.unwrap_or_default().as_bytes());
        world::digest(&text)
    }
}
impl<'a> View<'a> {
    pub fn new(
        mesh: &'a Mesh,
        t: &'a Terrain,
        physics: &'a Physics,
        name: &str,
        actor: Option<&str>,
    ) -> Result<Self> {
        let layer = mesh.layer(name)?;
        if let Some(id) = actor {
            layer.profile.check_actor(physics, id)?;
        }
        let shared = Shared::collect(mesh, physics, name, actor, &BTreeSet::new())?;
        Ok(Self {
            mesh,
            layer,
            physics,
            terrain: t,
            revision: shared.revision(actor),
            actor: actor.map(str::to_string),
            shared: Arc::new(shared),
            ignore: None,
        })
    }
    /// One obstacle set for every follower of a profile. Those in `skip`
    /// steer around each other and are resolved by local avoidance.
    pub fn crowd(
        mesh: &'a Mesh,
        physics: &'a Physics,
        name: &str,
        skip: &BTreeSet<&str>,
    ) -> Result<Arc<Shared<'a>>> {
        Shared::collect(mesh, physics, name, None, skip).map(Arc::new)
    }
    pub fn member(
        shared: &Arc<Shared<'a>>,
        mesh: &'a Mesh,
        t: &'a Terrain,
        physics: &'a Physics,
        name: &str,
        actor: &str,
    ) -> Result<Self> {
        let layer = mesh.layer(name)?;
        layer.profile.check_actor(physics, actor)?;
        Ok(Self {
            mesh,
            layer,
            physics,
            terrain: t,
            revision: shared.revision(Some(actor)),
            actor: Some(actor.into()),
            shared: shared.clone(),
            ignore: Some(actor.into()),
        })
    }
    pub fn moved(&self) -> &[String] {
        &self.shared.moved
    }
    pub(super) fn validate_static(mesh: &Mesh, physics: &Physics) -> Result<()> {
        let mut bodies = physics.bodies().peekable();
        for (id, (p, q)) in mesh.fixed.iter() {
            while bodies.next_if(|(key, ..)| *key < id.as_str()).is_some() {}
            if bodies
                .next_if(|(key, ..)| *key == id.as_str())
                .is_none_or(|(_, _, v)| !v.enabled || v.translation != *p || v.rotation != *q)
            {
                return Err(format!(
                    "static navigation input {id} changed. Declare it in navigation.blockers or use a kinematic body"
                ));
            }
        }
        Ok(())
    }
    pub fn at(&self, n: Cell) -> Point {
        self.layer.spans[n as usize].at
    }
    pub fn profile(&self) -> &Profile {
        &self.layer.profile
    }
    pub fn blocked(&self, from: Point, to: Point, link: Option<&Link>) -> Result<Option<Block>> {
        if self.shared.moved.is_empty() {
            return Ok(None);
        }
        let hit = bake::blocked(
            &self.shared.index,
            self.terrain,
            self.profile(),
            from,
            to,
            self.ignore.as_deref(),
        )?;
        Ok(hit.map(|h| {
            let door = link.is_some_and(|l| l.kind == Kind::Door && l.body.as_ref() == Some(&h.id));
            Block::new(
                if door { "doorClosed" } else { "obstacle" },
                Some(&h.id),
                link,
            )
        }))
    }
    /// Blocked even without the profile's padding. A body that only rests
    /// against its neighbour may still leave.
    pub fn wedged(&self, from: Point, to: Point) -> Result<bool> {
        let mut bare = self.profile().clone();
        bare.padding = 0.;
        Ok(bake::blocked(
            &self.shared.index,
            self.terrain,
            &bare,
            from,
            to,
            self.ignore.as_deref(),
        )?
        .is_some())
    }
    /// All that is solid for a follower: what the bake saw and what has come or moved since.
    fn whole(&self) -> &QueryIndex<'a> {
        self.shared.whole.get_or_init(|| {
            let live = &self.shared.moved;
            self.physics
                .query_index_with(|id, _, _| live.binary_search_by(|x| x.as_str().cmp(id)).is_ok())
        })
    }
    /// Whether the body gets from `a` to `b` on a straight line, over joined floor all the way. A
    /// route from cell centre to cell centre was checked when it was planned. A line across it was
    /// not. The profile's padding is left out, so a body that slides along a wall still has a way on.
    pub fn straight(&self, a: Point, b: Point) -> Result<bool> {
        let [x, z] = self.layer.grid.spacing;
        let Some(mut here) = self.layer.pick(a) else {
            return Ok(false);
        };
        let n = (dist(a, b) / (0.45 * x.min(z))).ceil().max(1.) as usize;
        for i in 1..=n {
            let q = Vec3::from(a).lerp(Vec3::from(b), i as f32 / n as f32);
            // The floor may rise and fall between the two ends.
            let Some(next) = self.layer.pick([q.x, self.at(here)[1], q.z]) else {
                return Ok(false);
            };
            if next != here
                && !self.layer.spans[here as usize]
                    .edges
                    .iter()
                    .any(|e| e.to == next && e.link.is_none())
            {
                return Ok(false);
            }
            here = next;
        }
        if self.layer.pick(b) != Some(here) {
            return Ok(false);
        }
        let mut bare = self.profile().clone();
        bare.padding = 0.;
        Ok(bake::blocked(self.whole(), self.terrain, &bare, a, b, self.ignore.as_deref())?.is_none())
    }
    /// The free cell closest to a point where the body can't stand, on the side of `from` if there is
    /// a choice.
    pub fn beside(&self, from: Point, to: Point) -> Result<Option<Cell>> {
        const LEAN: f32 = 0.1;
        let grid = &self.layer.grid;
        let [x, z] = grid.spacing;
        let way = dist(from, to);
        let mut best = None::<(f32, Cell)>;
        for ring in 0..=BESIDE {
            // No cell further out can be better.
            let near = (ring as f32 - 1.).max(0.) * x.min(z);
            if best.is_some_and(|b| b.0 <= near + LEAN * (way - near).abs()) {
                break;
            }
            for i in -ring..=ring {
                for j in -ring..=ring {
                    if i.abs().max(j.abs()) != ring {
                        continue;
                    }
                    let at = [to[0] + i as f32 * x, to[1], to[2] + j as f32 * z];
                    let Some(column) = grid.column(at) else {
                        continue;
                    };
                    for &n in self.layer.columns[column].iter() {
                        let at = self.at(n);
                        let score = dist(to, at) + LEAN * dist(from, at) + (at[1] - to[1]).abs();
                        if best.is_none_or(|(s, c)| score < s || score == s && n < c)
                            && self.blocked(at, at, None)?.is_none()
                        {
                            best = Some((score, n));
                        }
                    }
                }
            }
        }
        Ok(best.map(|b| b.1))
    }
    pub fn dock(&self, link: &Link, at: Point, tolerance: f32) -> Result<bool> {
        let hit = bake::support(
            &self.shared.index,
            self.terrain,
            self.profile(),
            at,
            tolerance,
            self.ignore.as_deref(),
        )?;
        Ok(hit.is_some_and(|h| Some(h.id.as_str()) == link.body.as_deref()))
    }
    pub fn link_at(&self, id: u16) -> &'a Link {
        self.layer.link(&self.mesh.config, id)
    }
    /// One direction of a jump, drop or climb against the live blockers.
    pub fn hop(&self, l: &Link, a: Point, b: Point) -> Result<Option<Block>> {
        if self.shared.moved.is_empty() {
            return Ok(None);
        }
        let course = hop::Course::new(&self.profile().traversal, l.kind, a, b)
            .map_err(|e| format!("{}: {e}", l.id))?;
        for w in course.path().windows(2) {
            if let Some(hit) = self.blocked(w[0], w[1], Some(l))? {
                return Ok(Some(hit));
            }
        }
        Ok(None)
    }
    pub fn link(&self, id: u16) -> Result<Option<Block>> {
        let l = self.link_at(id);
        let [a, b] = match &self.layer.links[id as usize] {
            Ok(v) => *v,
            Err(e) => return Ok(Some(Block::new(e, None, Some(l)))),
        };
        let (a, b) = (self.at(a), self.at(b));
        if l.kind.hop() {
            return self.hop(l, a, b);
        }
        if l.kind == Kind::Platform {
            let body = l.body.as_deref().unwrap();
            if self.physics.pose(body).is_none_or(|p| !p.enabled)
                || !self.moved().iter().any(|name| name == body)
            {
                return Ok(Some(Block::new("platformDisabled", Some(body), Some(l))));
            }
            if let Some(ride) = &l.ride {
                if let Some(hit) = self.blocked(a, ride.board, Some(l))? {
                    return Ok(Some(hit));
                }
                return self.blocked(ride.exit, b, Some(l));
            }
            let n = (dist(a, b) / 0.18).ceil().clamp(2., 192.) as usize;
            // Check the span between the two approach cells. Moving bridges
            // must still provide support halfway across their aperture.
            let depth = self.profile().step_height.max(0.05) + 0.035;
            let mid = Vec3::from(a).lerp(Vec3::from(b), 0.5).to_array();
            if !self.dock(l, mid, depth)? {
                return Ok(Some(Block::new("platformAway", Some(body), Some(l))));
            }
            for i in 1..n {
                let q = Vec3::from(a)
                    .lerp(Vec3::from(b), i as f32 / n as f32)
                    .to_array();
                if self.dock(l, q, depth)? {
                    continue;
                }
                if self.layer.pick(q).is_none() {
                    return Ok(Some(Block::new("platformGap", Some(body), Some(l))));
                }
            }
        }
        self.blocked(a, b, Some(l))
    }
    pub fn edge(&self, n: Cell, e: &Edge) -> Result<Option<Block>> {
        if let Some(l) = e.link {
            let link = self.link_at(l);
            if link.kind.hop() {
                return self.hop(link, self.at(n), self.at(e.to));
            }
            return self.link(l);
        }
        let from = &self.layer.spans[n as usize];
        if self.shared.moved.is_empty()
            || self.profile().medium.is_walk() && !self.shared.near(self.layer, self.physics, from.column)
        {
            return Ok(None);
        }
        if let Some(sides) = e.sides {
            for k in sides {
                if let Some(hit) = self.blocked(self.at(k), self.at(k), None)? {
                    return Ok(Some(hit));
                }
            }
        }
        self.passage(from, &self.layer.spans[e.to as usize])
    }
    /// The way from one floor to the next. On a step a body rises before it or
    /// comes down behind it, so a straight line doesn't tell what its head
    /// meets there. What hangs low over a step can shut it one way only.
    fn passage(&self, a: &bake::Span, b: &bake::Span) -> Result<Option<Block>> {
        let p = self.profile();
        let straight = self.blocked(a.at, b.at, None)?;
        if !p.medium.is_walk() || !a.steps(b) {
            return Ok(straight);
        }
        let ignore = self.ignore.as_deref();
        let hit = |shape, a, b| -> Result<Option<Block>> {
            let hit = bake::swept(&self.shared.index, self.terrain, shape, p.filter(ignore), a, b)?;
            Ok(hit.map(|h| Block::new("obstacle", Some(&h.id), None)))
        };
        let block = match straight {
            Some(block) => block,
            // On two level treads a body is never higher than on the upper one.
            None => {
                let level = a.normal[1].min(b.normal[1]) >= 0.99999;
                let (_, high, front) = graph::tread(p, a.at, b.at);
                let crown = p.crown(if level { 0. } else { p.step_height });
                match hit(crown, [front[0], high[1], front[2]], high)? {
                    Some(block) => block,
                    None => return Ok(None),
                }
            }
        };
        // No room to stand at one end, or something in the way of the torso.
        if self.blocked(b.at, b.at, None)?.is_some()
            || hit(p.crown(-p.step_height), a.at, b.at)?.is_some()
            || self.blocked(a.at, a.at, None)?.is_some()
        {
            return Ok(Some(block));
        }
        // It hangs beside the step. The character controller has to try.
        let free = graph::walk(self.whole(), self.terrain, p, ignore, [a.at, b.at])?;
        Ok((!free).then_some(block))
    }
    pub fn links(&self) -> Result<Vec<Value>> {
        self.mesh.config.links.iter().enumerate().map(|(i,l)|{
            let hit=self.link(i as u16)?;
            let mut row=json!({"id":l.id,"kind":l.kind,"body":l.body,"from":l.from,"to":l.to,
                "bidirectional":l.bidirectional,"open":hit.is_none(),"blocked":hit,
                "cells":self.layer.links[i].as_ref().ok(),"width":l.width,"extraCost":l.extra_cost});
            if let Some(r)=&l.ride{
                row["ride"]=json!(r);
                row["dockedAtFrom"]=json!(self.dock(l,r.board,r.tolerance)?);
                row["dockedAtTo"]=json!(self.dock(l,r.exit,r.tolerance)?)
            }
            Ok(row)
        }).collect()
    }
}

impl Mesh {
    pub fn inspect(
        &self,
        t: &Terrain,
        p: &Physics,
        profile: &str,
        actor: Option<&str>,
        source: bool,
    ) -> Result<Value> {
        let v = View::new(self, t, p, profile, actor)?;
        let l = v.layer;
        let mut out = json!({"configured":true,"meshRevision":self.revision,"navigationRevision":v.revision,
            "profile":profile,"agent":l.profile,"actor":actor,"grid":l.grid,
            "profiles":self.config.profiles.keys().collect::<Vec<_>>(),
            "stats":l.stats_view(),"polygons":l.polygons().len(),"staticBodies":self.fixed.len(),
            "blockerCount":v.moved().len(),"links":v.links()?,
            "medium":l.profile.medium,"traversals":l.hops.len()-l.spare.len(),
            "avoidance":self.config.avoidance,
            "limits":{"expansionsPerTick":self.config.expansions_per_tick,"maxExpansions":MAX_EXPANSIONS,
            "followers":MAX_FOLLOWERS,"followerSearch":MAX_SEARCH,"routeCells":MAX_ROUTE,
            "rebakePerTick":self.config.rebake_per_tick}});
        if source {
            out["source"] = json!(self.config)
        }
        Ok(out)
    }
    pub fn page(
        &self,
        t: &Terrain,
        p: &Physics,
        profile: &str,
        actor: Option<&str>,
        table: &str,
        (offset, limit): (usize, usize),
    ) -> Result<Value> {
        if !(1..=256).contains(&limit) {
            return Err("navigation page limit 1–256".into());
        }
        let v = View::new(self, t, p, profile, actor)?;
        let l = v.layer;
        let total = match table {
            "polygons" => l.polygons().len(),
            "cells" => l.spans.len(),
            "portals" => l.portals().len(),
            "blockers" => v.moved().len(),
            "traversals" => l.hops.len(),
            _ => {
                return Err("navigation table must be polygons, cells, portals, blockers or traversals".into());
            }
        };
        if offset > total {
            return Err("navigation offset beyond end".into());
        }
        let end = (offset + limit).min(total);
        let mut rows = vec![];
        for k in offset..end {
            rows.push(match table {
                "polygons" => json!(l.polygons()[k]),
                "portals" => json!(l.portals()[k]),
                "traversals" => {
                    // Generated jumps, drops and climbs follow the authored links.
                    let slot = self.config.links.len() + k;
                    let hop = &l.hops[k];
                    match &l.links[slot] {
                        Ok(pair) if !l.spare.contains(&(k as u16)) => {
                            let hit = v.link(slot as u16)?;
                            let cost = l.spans[pair[0] as usize]
                                .edges
                                .iter()
                                .find(|e| e.link == Some(slot as u16))
                                .map(|e| e.cost as f32 / 1000.);
                            json!({"id":hop.id,"kind":hop.kind,"from":hop.from,"to":hop.to,"cells":pair,
                                "bidirectional":hop.bidirectional,"cost":cost,"open":hit.is_none(),"blocked":hit})
                        }
                        _ => json!({"id":hop.id,"removed":true}),
                    }
                }
                "blockers" => {
                    let id = &v.moved()[k];
                    let b = p.body(id).unwrap();
                    let s = p.pose(id).unwrap();
                    json!({"id":id,"kind":b.kind,"translation":s.translation,"rotation":s.rotation,
                    "velocity":s.velocity,"layer":b.layer,"mask":b.mask})
                }
                _ => {
                    let cell = &l.spans[k];
                    if cell.dead() {
                        json!({"id":k,"removed":true})
                    } else {
                        json!({"id":k,"polygon":l.poly_of(k as Cell),"foot":cell.at,"normal":cell.normal,
                       "support":cell.support.as_ref(),"blocked":v.blocked(cell.at,cell.at,None)?,
                       "edges":cell.edges[..]})
                    }
                }
            })
        }
        Ok(json!({"table":table,"profile":profile,"actor":actor,
         "meshRevision":self.revision,"navigationRevision":v.revision,
         "total":total,"rows":rows,"offset":offset,"next":(end<total).then_some(end)}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_revision_changes_with_the_others_and_not_with_the_actor_itself() {
        let mesh = Mesh::bake(
            &serde_json::from_value(json!({"bounds":[-6,-4,6,4]})).unwrap(),
            &serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap(),
            -2.,
            &Physics::default(),
        )
        .unwrap();
        let t = serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap();
        let mut physics = Physics::default();
        for i in 0..9 {
            let body = world::Body {
                kind: BodyKind::Kinematic,
                shape: Shape::Capsule { radius: 0.3, half_height: 0.6 },
                ..Default::default()
            };
            physics.insert(&format!("w{i}"), &body, [i as f32 - 4.1, 0.9, 0.3], UNIT).unwrap();
        }
        let ids: Vec<_> = (0..9).map(|i| format!("w{i}")).collect();
        let see = |physics: &Physics, skip: &[&str]| {
            let skip = skip.iter().copied().collect();
            let shared = View::crowd(&mesh, physics, "walk", &skip).unwrap();
            let member = |id: &String| View::member(&shared, &mesh, &t, physics, "walk", id).unwrap().revision;
            ids.iter().map(member).collect::<Vec<_>>()
        };
        let put = |physics: &mut Physics, id: &str, translation, rotation| {
            physics.apply(id, world::BodyAction::Teleport { translation, rotation }).unwrap()
        };
        let before = see(&physics, &[]);
        assert_eq!(before.iter().collect::<BTreeSet<_>>().len(), 9);
        for (id, rev) in ids.iter().zip(&before) {
            assert_eq!(rev.len(), 64);
            // The shared set and one of its own say the same, whether the actor is in the set or not.
            assert_eq!(View::new(&mesh, &t, &physics, "walk", Some(id)).unwrap().revision, *rev);
        }
        assert_eq!(see(&physics, &["w4"])[4], before[4]);
        assert_ne!(see(&physics, &["w4"])[3], before[3]);
        for (at, turn) in [([-5., 0.9, 0.3], UNIT), ([-4.1, 0.9, 0.3], [0., 1., 0., 0.])] {
            put(&mut physics, "w0", at, turn);
            for (k, (now, then)) in see(&physics, &[]).iter().zip(&before).enumerate() {
                assert_eq!(now == then, k == 0, "w{k}");
            }
        }
        put(&mut physics, "w0", [-4.1, 0.9, 0.3], UNIT);
        assert_eq!(see(&physics, &[]), before);
        // Two that change places are not the same world.
        put(&mut physics, "w0", [-3.1, 0.9, 0.3], UNIT);
        put(&mut physics, "w1", [-4.1, 0.9, 0.3], UNIT);
        assert_ne!(see(&physics, &[])[5], before[5]);
    }
}
