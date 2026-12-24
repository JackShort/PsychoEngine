//! A query-local overlay never alters the immutable polygon bake. Rechecking
//! a ticket tests only its remaining corridor, so an obstacle elsewhere can
//! change the world revision without discarding a valid route.
use super::*;
use bake::Layer;
use graph::Edge;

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
    whole: std::cell::OnceCell<QueryIndex<'a>>,
    pub moved: Vec<String>,
    live: Vec<(&'a str, Point, [f32; 4])>,
    stamp: String,
    rests: Arc<BTreeMap<String, String>>,
}
/// The revisions of the followers that are obstacles themselves, by profile. They are derived from
/// the obstacles alone and kept while those stay the same, so they never take part in equality or
/// in a snapshot.
#[derive(Clone, Debug, Default)]
pub(super) struct Rests(BTreeMap<String, (Stamp, Arc<BTreeMap<String, String>>)>);
/// Whether followers steer around each other, and the fingerprint of all obstacles.
type Stamp = (bool, String);
impl PartialEq for Rests {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
/// The fewest of them worth more than one thread.
const MANY: usize = if cfg!(debug_assertions) { 4 } else { 32 };
pub(super) struct View<'a> {
    pub mesh: &'a Mesh,
    pub terrain: &'a Terrain,
    pub physics: &'a Physics,
    pub layer: &'a Layer,
    pub actor: Option<String>,
    pub revision: String,
    shared: std::rc::Rc<Shared<'a>>,
    ignore: Option<String>,
}
impl<'a> Shared<'a> {
    fn collect(
        mesh: &'a Mesh,
        physics: &'a Physics,
        name: &str,
        actor: Option<&str>,
        skip: &BTreeSet<String>,
    ) -> Result<Self> {
        let profile = &mesh.layer(name)?.profile;
        View::validate_static(mesh, physics)?;
        let is_live_static = |id: &str| {
            mesh.config.blockers.iter().any(|b| b == id)
                || mesh.config.links.iter().any(|l| l.body.as_deref() == Some(id))
        };
        let include = |id: &str, b: &world::Body, _: &world::physics::Pose| {
            let baked_static = if mesh.tiled.is_some() {
                b.kind == BodyKind::Static && !is_live_static(id)
            } else {
                mesh.fixed.contains_key(id)
            };
            !baked_static
                && Some(id) != actor
                && !skip.contains(id)
                && !b.sensor
                && b.mask & profile.layer != 0
                && b.layer & profile.mask != 0
        };
        let mut live = vec![];
        for (id, body, p) in physics.bodies() {
            if include(id, body, p) && p.enabled {
                live.push((id, p.translation, p.rotation))
            }
        }
        let stamp = world::fingerprint(&(&mesh.revision, name, actor, &live));
        let moved = live.iter().map(|(id, _, _)| id.to_string()).collect();
        let index = physics.query_index_where(include);
        Ok(Self {
            index,
            whole: Default::default(),
            moved,
            live,
            stamp,
            rests: Default::default(),
        })
    }
    fn holds(&self, id: &str) -> bool {
        self.moved.binary_search_by(|v| v.as_str().cmp(id)).is_ok()
    }
    /// The revision of each follower in `ids`, which are in order. It is the fingerprint of all
    /// obstacles but the follower itself. Their text is written once. When followers steer around
    /// each other, what comes before one of them is also hashed only once for all after it.
    fn rest(&self, mesh: &Mesh, name: &str, ids: &[&str], steering: bool) -> Vec<String> {
        let head = |actor: Option<&str>| {
            let mut text = serde_json::to_vec(&(&mesh.revision, name, actor)).expect("serializable state");
            text.pop();
            text.extend(b",[");
            text
        };
        let mut text = vec![];
        let mut starts = Vec::with_capacity(self.live.len() + 1);
        for body in &self.live {
            starts.push(text.len());
            serde_json::to_writer(&mut text, body).expect("serializable state");
            text.push(b',');
        }
        starts.push(text.len());
        // No comma follows the last one.
        let end = text.len().saturating_sub(1);
        let live = &self.live;
        let others = |id: &str| match live.binary_search_by(|b| b.0.cmp(id)) {
            Ok(k) if k + 1 == live.len() => (&text[..starts[k].saturating_sub(1)], &text[..0]),
            Ok(k) => (&text[..starts[k]], &text[starts[k + 1]..end]),
            Err(_) => (&text[..end], &text[..0]),
        };
        world::parallel::par_map_chunks(ids, MANY, 1, |_, ids| {
            let mut shared = blake3::Hasher::new();
            shared.update(&head(None));
            let mut done = 0;
            ids.iter()
                .map(|id| {
                    let (before, after) = others(id);
                    let mut all = if steering {
                        shared.update(&before[done..]);
                        done = before.len();
                        shared.clone()
                    } else {
                        let mut own = blake3::Hasher::new();
                        own.update(&head(Some(id))).update(before);
                        own
                    };
                    let stamp = all.update(after).update(b"]]").finalize().to_hex();
                    if steering { world::fingerprint(&(stamp.as_str(), id)) } else { stamp.to_string() }
                })
                .collect()
        })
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
            revision: shared.stamp.clone(),
            actor: actor.map(str::to_string),
            shared: std::rc::Rc::new(shared),
            ignore: None,
        })
    }
    /// One obstacle set for every follower of a profile. Followers that
    /// steer around each other are left out and resolved by local avoidance.
    /// Without `steering` each one sees all the others.
    pub fn crowd(
        mesh: &'a Mesh,
        physics: &'a Physics,
        name: &str,
        skip: &BTreeSet<String>,
        goals: &BTreeMap<String, Goal>,
        kept: &mut Rests,
        steering: bool,
    ) -> Result<std::rc::Rc<Shared<'a>>> {
        let mut shared = Shared::collect(mesh, physics, name, None, skip)?;
        let (stamp, rests) = kept.0.entry(name.into()).or_default();
        if stamp.0 != steering || stamp.1 != shared.stamp {
            *stamp = (steering, shared.stamp.clone());
            *rests = Default::default();
        }
        // Of those that steer, only a follower at rest is part of its own obstacle set. Coming
        // to rest is no change in the world for it, so it must not plan again.
        let new = goals
            .iter()
            .filter(|(id, goal)| {
                goal.profile == name && !rests.contains_key(*id) && (!steering || shared.holds(id))
            })
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>();
        if !new.is_empty() {
            let revisions = shared.rest(mesh, name, &new, steering);
            Arc::make_mut(rests).extend(new.into_iter().map(str::to_owned).zip(revisions));
        }
        shared.rests = rests.clone();
        Ok(std::rc::Rc::new(shared))
    }
    pub fn member(
        shared: &std::rc::Rc<Shared<'a>>,
        mesh: &'a Mesh,
        t: &'a Terrain,
        physics: &'a Physics,
        name: &str,
        actor: &str,
    ) -> Result<Self> {
        let layer = mesh.layer(name)?;
        layer.profile.check_actor(physics, actor)?;
        let rest = shared.rests.get(actor);
        Ok(Self {
            mesh,
            layer,
            physics,
            terrain: t,
            revision: rest
                .cloned()
                .unwrap_or_else(|| world::fingerprint(&(&shared.stamp, actor))),
            actor: Some(actor.into()),
            shared: shared.clone(),
            ignore: rest.map(|_| actor.into()),
        })
    }
    pub fn moved(&self) -> &[String] {
        &self.shared.moved
    }
    pub(super) fn validate_static(mesh: &Mesh, physics: &Physics) -> Result<()> {
        for (id, (p, q)) in &mesh.fixed {
            if physics
                .pose(id)
                .is_none_or(|v| !v.enabled || v.translation != *p || v.rotation != *q)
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
        if self.shared.moved.is_empty() {
            return Ok(None);
        }
        if let Some(sides) = e.sides {
            for k in sides {
                if let Some(hit) = self.blocked(self.at(k), self.at(k), None)? {
                    return Ok(Some(hit));
                }
            }
        }
        self.passage(&self.layer.spans[n as usize], &self.layer.spans[e.to as usize])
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
        let whole = self.shared.whole.get_or_init(|| {
            let live = &self.shared.moved;
            self.physics.query_index_where(|id, b, _| {
                b.kind == BodyKind::Static && !b.sensor
                    || live.binary_search_by(|x| x.as_str().cmp(id)).is_ok()
            })
        });
        let free = graph::walk(whole, self.terrain, p, ignore, [a.at, b.at])?;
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
                       "edges":cell.edges})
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
    /// The revision is in the state and in saves, so its value must stay the one of the plain way.
    #[test]
    fn a_follower_at_rest_has_the_fingerprint_of_all_other_obstacles() {
        let mesh = Mesh::bake(
            &serde_json::from_value(json!({"bounds":[-6,-4,6,4]})).unwrap(),
            &serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap(),
            -2.,
            &Physics::default(),
        )
        .unwrap();
        for (count, steering) in [(1, true), (2, true), (9, true), (1, false), (2, false), (9, false)] {
            let mut physics = Physics::default();
            for i in 0..count {
                let body = world::Body {
                    kind: BodyKind::Kinematic,
                    shape: Shape::Capsule { radius: 0.3, half_height: 0.6 },
                    ..Default::default()
                };
                physics.insert(&format!("w{i}"), &body, [i as f32 - 4.1, 0.9, 0.3], UNIT).unwrap();
            }
            let goals: BTreeMap<String, Goal> = (0..count)
                .filter(|i| i % 4 != 1)
                .map(|i| (format!("w{i}"), serde_json::from_value(json!({"to":[0,0,0]})).unwrap()))
                .collect();
            let mut kept = Rests::default();
            for threads in [1, 3, 16, 16] {
                world::parallel::with_threads(threads, || {
                    if threads < 16 {
                        kept = Rests::default();
                    }
                    let shared =
                        View::crowd(&mesh, &physics, "walk", &BTreeSet::new(), &goals, &mut kept, steering).unwrap();
                    assert_eq!(shared.rests.len(), goals.len());
                    for id in goals.keys() {
                        let others = shared.live.iter().filter(|b| b.0 != id).collect::<Vec<_>>();
                        let me = (!steering).then_some(id);
                        let mut stamp = world::fingerprint(&(&mesh.revision, "walk", me, others));
                        if steering {
                            stamp = world::fingerprint(&(stamp, id));
                        } else {
                            let t = serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap();
                            let alone = View::new(&mesh, &t, &physics, "walk", Some(id)).unwrap();
                            assert_eq!(alone.revision, stamp);
                        }
                        assert_eq!(shared.rests[id], stamp, "{id} of {count}");
                    }
                });
            }
            // One that moves changes the revision of all others, and not its own.
            let before = kept.0["walk"].1.clone();
            physics
                .apply("w0", world::BodyAction::Teleport { translation: [-5., 0.9, 0.3], rotation: UNIT })
                .unwrap();
            let shared =
                View::crowd(&mesh, &physics, "walk", &BTreeSet::new(), &goals, &mut kept, steering).unwrap();
            for id in goals.keys() {
                assert_eq!(shared.rests[id] == before[id], id == "w0");
            }
        }
    }
}
