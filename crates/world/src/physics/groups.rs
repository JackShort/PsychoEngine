//! Sleeping groups are left out of a tick while other bodies move.
//!
//! Bodies that touch, nearly touch, share a joint or ride one another form a
//! group. When a tick leaves a group as it was, bit for bit, the next tick
//! would do the same, unless a body from outside comes near. So a tick visits
//! only the other groups and the static bodies around them. A tree over the
//! bounds of all that is left out tells when a moving body reaches some of it.
//! The tick then starts over with that group in it.
//!
//! This is memory and not state, like the patches of resting pairs. Which
//! groups are left out never shows in a result, so it may be decided lazily,
//! by what pays.
//!
//! Bodies have the number of their ID in the order of all. When some come or
//! go, the next tick numbers the rest anew in one pass, and nothing else wakes.
use super::*;
use crate::physics::query::Numbered;
use std::collections::BTreeSet;
use std::sync::Arc;

const NONE: u32 = u32::MAX;
/// Fewer bodies than this are not worth leaving out while others move.
const LEAST: usize = if cfg!(any(debug_assertions, test)) { 1 } else { 16 };
/// Most doublings of the wait after searches that brought little.
const PATIENCE: u32 = 6;
/// A division that lasts fewer ticks than this did not pay.
const SHORT: u32 = 16;
/// The groups are found anew after as many bodies came or went as there are,
/// and at least this many. Each leaves a little behind that every tick visits.
const WORN: usize = if cfg!(any(debug_assertions, test)) { 64 } else { 1024 };

/// Decides when to look for groups to leave out. A search costs about as much
/// as visiting every body once, so it waits until idle bodies have cost that.
#[derive(Clone, Debug, Default)]
pub(in crate::physics) struct Watch {
    spent: usize,
    patience: u32,
    /// Search after the next tick, whatever the last searches brought.
    now: bool,
}

impl Watch {
    /// Note a tick that visited this many idle and busy bodies of a world.
    pub(super) fn due(&mut self, idle: usize, busy: usize, count: usize) -> bool {
        // Without a busy body the whole world may rest, which saves the most.
        let patience = if busy == 0 { self.patience.min(1) } else { self.patience };
        self.spent += if busy == 0 { count } else { idle };
        if !self.now && (idle == 0 || self.spent < count << patience) {
            return false;
        }
        (self.spent, self.now) = (0, false);
        true
    }
    /// A good division is given up because it is worn.
    pub(in crate::physics) fn renew(&mut self) {
        self.now = true;
    }
    fn judge(&mut self, paid: bool) {
        self.patience = if paid { 0 } else { (self.patience + 1).min(PATIENCE) };
    }
    /// A division was given up after this many ticks.
    pub(in crate::physics) fn ended(&mut self, age: u32) {
        if age < SHORT {
            self.judge(false);
        }
    }
}

/// The IDs of all bodies in order, in one piece of memory.
#[derive(Debug, Default)]
struct Ids {
    text: String,
    ends: Vec<u32>,
}

impl Ids {
    fn new<'a>(ids: impl Iterator<Item = &'a String>) -> Self {
        let mut all = Self::default();
        ids.for_each(|id| all.push(id));
        all
    }
    fn push(&mut self, id: &str) {
        self.text.push_str(id);
        self.ends.push(self.text.len() as u32);
    }
    fn get(&self, k: usize) -> &str {
        let start = if k == 0 { 0 } else { self.ends[k - 1] };
        &self.text[start as usize..self.ends[k] as usize]
    }
    fn find(&self, id: &str) -> Option<usize> {
        let (mut low, mut high) = (0, self.ends.len());
        while low < high {
            let middle = (low + high) / 2;
            match self.get(middle).cmp(id) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Some(middle),
            }
        }
        None
    }
}

/// One list for every group, in one piece of memory.
#[derive(Debug)]
struct Lists {
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Lists {
    fn new(groups: usize, pairs: &[(u32, u32)]) -> Self {
        let mut starts = vec![0; groups + 1];
        for &(g, _) in pairs {
            starts[g as usize + 1] += 1;
        }
        for g in 0..groups {
            starts[g + 1] += starts[g];
        }
        let mut next = starts.clone();
        let mut items = vec![0; pairs.len()];
        for &(g, item) in pairs {
            items[next[g as usize] as usize] = item;
            next[g as usize] += 1;
        }
        Self { starts, items }
    }
    fn of(&self, group: usize) -> &[u32] {
        &self.items[self.starts[group] as usize..self.starts[group + 1] as usize]
    }
    /// The groups that list an item.
    fn with(&self, item: u32) -> impl Iterator<Item = u32> + '_ {
        let places = (0u32..).zip(&self.items).filter(move |(_, i)| **i == item);
        places.map(|(k, _)| self.starts.partition_point(|&start| start <= k) as u32 - 1)
    }
    /// The same lists with the items that `place` has for them, or without
    /// those that have none, and with more groups of one item or none.
    fn renumbered(&self, place: impl Fn(u32) -> u32, more: impl Iterator<Item = Option<u32>>) -> Self {
        let mut all = Self { starts: Vec::with_capacity(self.starts.len()), items: Vec::with_capacity(self.items.len()) };
        all.starts.push(0);
        for g in 0..self.starts.len() - 1 {
            all.items.extend(self.of(g).iter().map(|&i| place(i)).filter(|&i| i != NONE));
            all.starts.push(all.items.len() as u32);
        }
        for item in more {
            all.items.extend(item);
            all.starts.push(all.items.len() as u32);
        }
        all
    }
}

/// A tree over the bounds of bodies, and the numbers that they have now.
#[derive(Clone, Debug)]
struct Tree {
    bounds: Arc<Numbered>,
    numbers: Vec<u32>,
}

impl Tree {
    fn new(items: Vec<(u32, Bounds)>) -> Self {
        let numbers = items.iter().map(|(b, _)| *b).collect();
        let bounds = (0..).zip(items).map(|(k, (_, bounds))| (k, bounds)).collect();
        Self { bounds: Arc::new(Numbered::new(bounds)), numbers }
    }
    fn items(&self) -> impl Iterator<Item = (u32, Bounds)> + '_ {
        let items = self.bounds.items().map(|(k, bounds)| (self.numbers[k as usize], bounds));
        items.filter(|(b, _)| *b != NONE)
    }
    fn visit(&self, region: Bounds, f: &mut impl FnMut(u32)) -> usize {
        self.bounds.visit(region, &mut |k| match self.numbers[k as usize] {
            NONE => {}
            b => f(b),
        })
    }
}

/// What came and went since the bodies got their numbers.
#[derive(Clone, Debug, Default)]
struct Changes {
    come: BTreeMap<String, Newcomer>,
    /// The numbers of those that went. One may have come back since, or
    /// another body under its ID.
    gone: Vec<u32>,
    /// Bodies that have to take part, by ID, because they may be new.
    needed: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug)]
enum Newcomer {
    Mobile,
    /// With its bounds, unless it is disabled.
    Static { bounds: Option<Bounds>, ccd: bool },
}

/// Where others notice a static body, if it is enabled.
fn footprint(entry: &Entry, plane: Option<Plane>) -> Option<Bounds> {
    let bounds = || geometry::Collider::from_entry(entry).bounds_in(plane).grow(MARGIN);
    entry.pose.enabled.then(bounds)
}

/// The groups of a world. Copies of the world share them.
#[derive(Debug)]
struct Layout {
    ids: Arc<Ids>,
    /// The group of every body. Static bodies have none.
    group: Vec<u32>,
    /// The bodies of each group and the static ones that its joints and frames
    /// refer to.
    bodies: Lists,
    /// Candidate pairs of each group, which count toward the limit.
    pairs: Vec<u32>,
    /// Groups that rest only as long as the whole world does. A rider is placed
    /// anew from its frame at every impact, and rounding might show that.
    loose: Vec<u32>,
    /// Static bodies and those left out, by their bounds. The first tree has
    /// those of the last search, and the others have what came since.
    trees: Vec<Tree>,
    /// Whether a body left out has `buoyancy`, or `ccd`.
    floats: bool,
    ccd: bool,
}

impl Layout {
    fn items(&self) -> impl Iterator<Item = (u32, Bounds)> + '_ {
        self.trees.iter().flat_map(Tree::items)
    }
    fn visit(&self, region: Bounds, f: &mut impl FnMut(u32)) -> usize {
        self.trees.iter().map(|tree| tree.visit(region, f)).sum()
    }
}

/// The static bodies and those left out, for casts. The tree over them is there
/// already, so a cast needs a new one only over the rest.
pub(in crate::physics) struct Resting {
    layout: Arc<Layout>,
    awake: Vec<bool>,
}

impl Resting {
    /// Report the ID of every body whose bounds meet `region`, and perhaps some
    /// near it. Returns the number of bounds that were tested.
    pub(in crate::physics) fn visit(&self, region: Bounds, f: &mut impl FnMut(&str)) -> usize {
        self.layout.visit(region, &mut |b| {
            let g = self.layout.group[b as usize];
            if g == NONE || !self.awake[g as usize] {
                f(self.layout.ids.get(b as usize));
            }
        })
    }
}

/// Which bodies the next tick visits.
#[derive(Clone, Debug)]
pub(in crate::physics) struct Groups {
    layout: Arc<Layout>,
    /// The joints of each group when the groups were found.
    links: Arc<Lists>,
    /// The groups that take part.
    awake: Vec<bool>,
    /// Those of them whose bodies are not listed yet.
    woken: Vec<u32>,
    /// The bodies that take part, as marks and as an ordered list.
    within: Vec<bool>,
    pub(super) bodies: Vec<u32>,
    /// The joints that take part. Some may be disabled.
    pub(super) joints: Vec<u32>,
    /// A body that can move for every contact event of the world.
    owners: Vec<u32>,
    /// The events of the groups that take part.
    pub(super) events: Vec<u32>,
    /// A body that can move for every cached warm-start manifold of the world.
    manifold_owners: Vec<u32>,
    /// The cached warm-start manifolds of the groups that take part.
    pub(super) manifolds: Vec<u32>,
    /// Candidate pairs of the groups left out.
    pub(super) idle_pairs: usize,
    /// Something was added since the lists were put in order.
    stale: bool,
    changes: Changes,
    /// How many bodies came or went since the groups were found.
    wear: usize,
    /// An action was applied since the last tick.
    pub(in crate::physics) asked: bool,
    /// The only ground outside the state. What a plugin makes is static bodies.
    /// If a tick ever reads ground from anywhere else, compare that here too.
    terrain: Arc<Terrain>,
    water: f32,
    /// Ticks since the groups were found.
    pub(in crate::physics) age: u32,
}

/// What a tick knows at its end, for the bodies it visited.
pub(super) struct View<'v, 'a> {
    pub world: &'v BTreeMap<String, Entry>,
    pub list: &'v [u32],
    pub joints: &'v [u32],
    pub bodies: &'v [Rigid<'a>],
    pub outputs: &'v [(Pose, u16, Option<f32>)],
    /// Bodies with a changed state, event, manifold or joint.
    pub changed: &'v [bool],
    /// Exact collision bounds for every visited body (with static/speculative padding).
    pub bounds: &'v [Bounds],
    pub seen: &'v Observations,
    pub links: &'v [Link<'v>],
    pub patches: &'v [Witnessed],
    pub terrain: &'v Terrain,
    pub water: f32,
    /// A water field moves with the clock.
    pub field: bool,
}

impl Groups {
    /// Divide the world into groups and choose those that the next ticks visit.
    /// None when hardly any can be left out.
    pub(super) fn find(view: &View, old: Option<&Self>, idle: usize, watch: &mut Watch) -> Option<Self> {
        let View { list, bodies, bounds, links, .. } = *view;
        let count = view.world.len();
        let end = bodies.len() - 1;
        let place = |i: usize| list[i] as usize;
        let mobile = |i: usize| i != end && bodies[i].body.kind != BodyKind::Static;
        let mut mover = vec![false; count];
        let mut parent = (0..count).collect::<Vec<_>>();
        let mut join = |a: usize, b: usize| {
            let (a, b) = (root(&mut parent, a), root(&mut parent, b));
            parent[a.max(b)] = a.min(b);
        };
        // The groups that this tick left out are what they were.
        let resting = old.map_or(vec![], |old| {
            (0..old.awake.len()).filter(|&g| !old.awake[g]).map(|g| (&*old.layout, g)).collect()
        });
        let first = |layout: &Layout, g: usize| layout.bodies.of(g)[0] as usize;
        for &(layout, g) in &resting {
            // Its own bodies come first, so the first is one that can move.
            for &b in layout.bodies.of(g).iter().filter(|&&b| layout.group[b as usize] != NONE) {
                mover[b as usize] = true;
                join(first(layout, g), b as usize);
            }
        }
        (0..end).for_each(|i| mover[place(i)] = mobile(i));
        let nearby = view.patches.iter().map(|w| w.pair).filter(|&(_, j)| j != end);
        let touching = view.seen.0.iter().map(|(pair, _)| *pair);
        let linked = links.iter().map(|l| l.pair);
        let riding = (0..end).filter_map(|i| Some((i, bodies[i].frame?)));
        for (i, j) in nearby.chain(touching).chain(linked).chain(riding) {
            if mobile(i) && mobile(j) {
                join(place(i), place(j));
            }
        }
        let mut busy = vec![false; count];
        for i in (0..end).filter(|&i| mobile(i)) {
            let r = &bodies[i];
            let rests = if r.dynamic() { view.outputs[i].0.sleeping } else { r.v == V::ZERO && r.w == V::ZERO };
            let floats = view.field && r.body.buoyancy > 0.;
            // The return of a disabled frame would concern its riders.
            let stranded = r.frame.is_none() && view.outputs[i].0.frame.is_some();
            if view.changed[i] || stranded || (r.enabled && (!rests || floats)) {
                busy[root(&mut parent, place(i))] = true;
            }
        }
        // A root is the lowest index of its group, so it comes first.
        let mut group = vec![NONE; count];
        let mut awake = vec![];
        let mut members = vec![];
        for b in (0..count).filter(|&b| mover[b]) {
            let r = root(&mut parent, b);
            if r == b {
                group[b] = awake.len() as u32;
                awake.push(busy[b]);
            } else {
                group[b] = group[r];
            }
            members.push((group[b], b as u32));
        }
        let mut joints = vec![];
        let mut pairs = vec![0; awake.len()];
        let mut loose = vec![];
        for &(layout, g) in &resting {
            let new = group[first(layout, g)];
            let anchors = layout.bodies.of(g).iter().filter(|&&b| layout.group[b as usize] == NONE);
            members.extend(anchors.map(|&b| (new, b)));
            joints.extend(old.into_iter().flat_map(|old| old.links.of(g)).map(|&j| (new, j)));
            pairs[new as usize] += layout.pairs[g];
            loose.extend(layout.loose.contains(&(g as u32)).then_some(new));
        }
        // Give a group what belongs to the end of a pair that can move.
        let of = |(i, j): Pair| group[place(if mobile(i) { i } else { j })];
        let anchor = |(i, j): Pair| [i, j].into_iter().find(|&k| !mobile(k)).map(|k| (of((i, j)), list[k]));
        for (link, &joint) in links.iter().zip(view.joints) {
            joints.push((of(link.pair), joint));
            members.extend(anchor(link.pair));
        }
        for (i, r) in bodies[..end].iter().enumerate() {
            if let Some(frame) = r.frame {
                loose.push(group[place(i)]);
                members.extend(anchor((i, frame)));
            }
        }
        for w in view.patches {
            pairs[of(w.pair) as usize] += 1;
        }
        loose.sort_unstable();
        loose.dedup();
        let woken = (0u32..).zip(&awake).filter(|(_, a)| **a).map(|(g, _)| g).collect::<Vec<_>>();
        let mut found = Self {
            links: Arc::new(Lists::new(awake.len(), &joints)),
            within: vec![false; count],
            bodies: vec![],
            joints: vec![],
            owners: vec![],
            events: vec![],
            manifold_owners: vec![],
            manifolds: vec![],
            idle_pairs: 0,
            stale: true,
            changes: Changes::default(),
            wear: 0,
            asked: false,
            terrain: old.map_or_else(|| Arc::new(view.terrain.clone()), |old| old.terrain.clone()),
            water: view.water,
            age: 0,
            layout: Arc::new(Layout {
                ids: old.map_or_else(|| Arc::new(Ids::new(view.world.keys())), |old| old.layout.ids.clone()),
                bodies: Lists::new(awake.len(), &members),
                group,
                pairs,
                loose,
                trees: vec![],
                floats: false,
                ccd: false,
            }),
            awake,
            woken,
        };
        if !found.woken.is_empty() {
            found.unsettle();
            for w in view.patches {
                let (i, j) = w.pair;
                if j == end {
                    continue;
                }
                // Statics around a busy body take part from the start.
                let (mover, other) = if mobile(i) { (i, j) } else { (j, i) };
                let g = found.layout.group[place(mover)];
                if !mobile(other) && found.awake[g as usize] {
                    found.include(list[other]);
                }
            }
        }
        found.gather();
        let out = |within: &[bool]| within.iter().filter(|w| !**w).count();
        let left = out(&found.within);
        watch.judge(left.saturating_sub(old.map_or(0, |old| out(&old.within))) >= idle.div_ceil(2));
        if !found.bodies.is_empty() && (left < LEAST || 4 * left < count) {
            return None;
        }
        let apart = |i: usize| bodies[i].enabled && !found.within[place(i)];
        let mut items = (0..end)
            .filter(|&i| bodies[i].enabled && (!mobile(i) || apart(i)))
            .map(|i| (list[i], bounds[i]))
            .collect::<Vec<_>>();
        if let Some(old) = old {
            items.extend(old.layout.items().filter(|(b, _)| !old.within[*b as usize]));
        }
        let floats = (0..end).any(|i| apart(i) && bodies[i].body.buoyancy > 0.);
        let ccd = bodies.iter().any(|r| r.enabled && r.body.ccd);
        let layout = Arc::get_mut(&mut found.layout).expect("not shared yet");
        layout.trees = vec![Tree::new(items)];
        layout.floats = floats || old.is_some_and(|old| old.layout.floats);
        layout.ccd = ccd || old.is_some_and(|old| old.layout.ccd);
        Some(found)
    }
    /// Whether the groups left out still have the ground and water they rest on.
    pub(in crate::physics) fn hold(&self, terrain: &Terrain, water_y: f32, field: bool) -> bool {
        (!self.layout.floats || (!field && self.water == water_y))
            && self.terrain.elevation.to_bits() == terrain.elevation.to_bits()
            && *self.terrain == *terrain
    }
    /// Whether no group takes part, so the tick has nothing to do.
    pub(in crate::physics) fn resting(&self) -> bool {
        self.bodies.is_empty() && self.woken.is_empty()
    }
    /// Bodies and pairs of a tick that visits everything, apart from the pairs
    /// of the groups that take part.
    pub(in crate::physics) fn need(&self) -> usize {
        self.within.len() + 1 + self.idle_pairs
    }
    pub(super) fn idle_events(&self) -> usize {
        self.owners.len() - self.events.len()
    }
    /// Whether a body left out may ask for swept tests.
    pub(super) fn ccd(&self) -> bool {
        self.layout.ccd
    }
    /// The static bodies and those left out.
    pub(in crate::physics) fn rest(&self) -> Resting {
        Resting { layout: self.layout.clone(), awake: self.awake.clone() }
    }
    /// The entries of all that `rest` lacks, and perhaps some static bodies.
    pub(in crate::physics) fn movers<'w>(&self, world: &'w BTreeMap<String, Entry>) -> Vec<(&'w String, &'w Entry)> {
        let mut movers = self.entries(world);
        let woken = self.woken.iter().flat_map(|&g| self.layout.bodies.of(g as usize));
        movers.extend(woken.filter_map(|&b| world.get_key_value(self.layout.ids.get(b as usize))));
        movers
    }
    /// Whether most bodies are left out.
    pub(in crate::physics) fn few(&self) -> bool {
        self.bodies.len() * 4 < self.within.len()
    }
    /// Let the group of a body take part, because something acts on the body.
    /// False when it has none, so that the change may concern any group.
    pub(in crate::physics) fn touch(&mut self, id: &str) -> bool {
        if let Some(new) = self.changes.come.get(id) {
            // One that can move takes part from the start.
            return matches!(new, Newcomer::Mobile);
        }
        let Some(b) = self.layout.ids.find(id) else { return false };
        if self.layout.group[b] == NONE {
            return false;
        }
        self.include(b as u32);
        true
    }
    pub(super) fn include(&mut self, body: u32) {
        let b = body as usize;
        match self.layout.group[b] {
            NONE => {
                if !std::mem::replace(&mut self.within[b], true) {
                    self.bodies.push(body);
                    self.stale = true;
                }
            }
            g => self.wake(g),
        }
    }
    /// Let a body take part, whatever it is.
    pub(in crate::physics) fn need_body(&mut self, id: &str) {
        self.changes.needed.insert(id.to_owned());
    }
    /// Let a joint and both its bodies take part, because it is new or holds
    /// them in another way. Their groups stay awake until the groups are found
    /// anew, and the joint is known then. False when neither body has a group.
    pub(in crate::physics) fn link(&mut self, joint: u32, ends: [&str; 2]) -> bool {
        let known = ends.map(|id| self.touch(id));
        for (id, _) in ends.into_iter().zip(known).filter(|(_, known)| !known) {
            self.need_body(id);
        }
        self.joints.push(joint);
        self.stale = true;
        known.contains(&true)
    }
    /// A joint goes, so later ones have the number before theirs.
    pub(in crate::physics) fn unlink(&mut self, joint: u32) {
        self.links = Arc::new(self.links.renumbered(|j| match j.cmp(&joint) {
            std::cmp::Ordering::Less => j,
            std::cmp::Ordering::Equal => NONE,
            std::cmp::Ordering::Greater => j - 1,
        }, std::iter::empty()));
        self.joints.retain(|&j| j != joint);
        self.joints.iter_mut().filter(|j| **j > joint).for_each(|j| *j -= 1);
    }
    /// Let every group take part that a static body may touch.
    fn disturb(&mut self, bounds: Bounds) {
        let layout = self.layout.clone();
        layout.visit(bounds, &mut |b| match layout.group[b as usize] {
            NONE => {}
            g => self.wake(g),
        });
    }
    /// A body comes into the world. False when that may concern any group.
    pub(in crate::physics) fn come(&mut self, id: &str, entry: &Entry, plane: Option<Plane>) -> bool {
        // Only a full tick checks what a body rides on.
        if entry.pose.frame.is_some() {
            return false;
        }
        let new = if entry.body.kind == BodyKind::Static {
            // It never looks for others, so they have to look for it.
            let bounds = footprint(entry, plane);
            bounds.into_iter().for_each(|b| self.disturb(b));
            Newcomer::Static { bounds, ccd: entry.body.ccd }
        } else {
            Newcomer::Mobile
        };
        self.changes.come.insert(id.to_owned(), new);
        true
    }
    /// A body goes, or a static one is about to change.
    pub(in crate::physics) fn go(&mut self, id: &str, entry: &Entry, plane: Option<Plane>) {
        if let Some(new) = self.changes.come.remove(id) {
            // It brought in all around it when it came.
            debug_assert_eq!(matches!(new, Newcomer::Mobile), entry.body.kind != BodyKind::Static);
            return;
        }
        let layout = self.layout.clone();
        let b = layout.ids.find(id).expect("a known body");
        match layout.group[b] {
            NONE => {
                footprint(entry, plane).into_iter().for_each(|b| self.disturb(b));
                layout.bodies.with(b as u32).for_each(|g| self.wake(g));
            }
            g => self.wake(g),
        }
        self.changes.gone.push(b as u32);
    }
    /// Forget the events and manifolds that went with bodies. Both name the
    /// ones that stay, in their order.
    pub(in crate::physics) fn drop_contacts(&mut self, events: &[bool], manifolds: &[bool]) {
        for (owners, stay) in [(&mut self.owners, events), (&mut self.manifold_owners, manifolds)] {
            debug_assert_eq!(owners.len(), stay.len());
            let mut stay = stay.iter();
            owners.retain(|_| *stay.next().unwrap_or(&true));
        }
        self.stale = true;
    }
    /// Whether so much came and went that the groups should be found anew.
    pub(in crate::physics) fn worn(&self) -> bool {
        self.wear + self.changes.come.len() + self.changes.gone.len() > self.within.len().max(WORN)
    }
    /// Whether the numbers are still those of the bodies in the world.
    pub(in crate::physics) fn settled(&self) -> bool {
        let Changes { come, gone, needed } = &self.changes;
        come.is_empty() && gone.is_empty() && needed.is_empty()
    }
    /// Number the bodies anew after some came or went.
    pub(in crate::physics) fn settle(&mut self) {
        if self.settled() {
            return;
        }
        let Changes { come, gone, needed } = std::mem::take(&mut self.changes);
        self.wear += come.len() + gone.len();
        self.stale = true;
        if !(come.is_empty() && gone.is_empty()) {
            self.renumber(come, &gone);
        }
        for id in needed {
            if let Some(b) = self.layout.ids.find(&id) {
                self.include(b as u32);
            }
        }
    }
    fn renumber(&mut self, come: BTreeMap<String, Newcomer>, gone: &[u32]) {
        let old = self.layout.clone();
        let count = self.within.len();
        let groups = self.awake.len() as u32;
        let mut went = vec![false; count];
        gone.iter().for_each(|&b| went[b as usize] = true);
        let mut ids = Ids { text: String::with_capacity(old.ids.text.len()), ends: Vec::with_capacity(count + come.len()) };
        let mut group = Vec::with_capacity(count + come.len());
        let mut within = Vec::with_capacity(count + come.len());
        // The new number of every body. One that came back, or another under its
        // ID, keeps the place in the lists of joints.
        let mut places = Vec::with_capacity(count);
        let (mut mobile, mut fixed, mut ccd) = (vec![], vec![], old.ccd);
        let mut come = come.into_iter().peekable();
        loop {
            let known = (places.len() < count).then(|| old.ids.get(places.len()));
            let number = ids.ends.len() as u32;
            if let Some((id, new)) = come.next_if(|(id, _)| known.is_none_or(|known| id.as_str() <= known)) {
                let back = known == Some(id.as_str());
                ids.push(&id);
                within.push(back && self.within[places.len()]);
                group.push(match new {
                    Newcomer::Mobile => groups + mobile.len() as u32,
                    Newcomer::Static { .. } => NONE,
                });
                match new {
                    Newcomer::Mobile => mobile.push(number),
                    Newcomer::Static { bounds, ccd: swept } => {
                        fixed.extend(bounds.map(|b| (number, b)));
                        ccd |= swept && bounds.is_some();
                    }
                }
                if back {
                    places.push(number);
                }
            } else if let Some(id) = known {
                let b = places.len();
                if went[b] {
                    places.push(NONE);
                    continue;
                }
                ids.push(id);
                within.push(self.within[b]);
                group.push(old.group[b]);
                places.push(number);
            } else {
                break;
            }
        }
        let place = |b: u32| places[b as usize];
        for list in [&mut self.bodies, &mut self.owners, &mut self.manifold_owners] {
            list.iter_mut().for_each(|b| *b = place(*b));
        }
        self.bodies.retain(|&b| b != NONE);
        let mut trees = old.trees.clone();
        for b in trees.iter_mut().flat_map(|tree| &mut tree.numbers).filter(|b| **b != NONE) {
            *b = if went[*b as usize] { NONE } else { place(*b) };
        }
        // A tree takes in the last ones that are not larger, so few remain.
        if !fixed.is_empty() {
            while let Some(last) = trees.pop_if(|last| last.numbers.len() <= 2 * fixed.len()) {
                fixed.extend(last.items());
            }
            trees.push(Tree::new(fixed));
        }
        let mut pairs = old.pairs.clone();
        pairs.resize(old.pairs.len() + mobile.len(), 0);
        self.within = within;
        self.awake.resize(self.awake.len() + mobile.len(), true);
        self.woken.extend(groups..groups + mobile.len() as u32);
        self.layout = Arc::new(Layout {
            ids: Arc::new(ids),
            group,
            bodies: old.bodies.renumbered(place, mobile.iter().map(|&b| Some(b))),
            pairs,
            loose: old.loose.clone(),
            trees,
            floats: old.floats,
            ccd,
        });
        if !mobile.is_empty() {
            self.links = Arc::new(self.links.renumbered(|j| j, mobile.iter().map(|_| None)));
            self.unsettle();
        }
    }
    fn wake(&mut self, g: u32) {
        if !std::mem::replace(&mut self.awake[g as usize], true) {
            self.woken.push(g);
            self.stale = true;
            self.unsettle();
        }
    }
    /// Some group takes part, so the loose ones do as well.
    fn unsettle(&mut self) {
        for &g in &self.layout.loose {
            if !std::mem::replace(&mut self.awake[g as usize], true) {
                self.woken.push(g);
            }
        }
    }
    fn gather(&mut self) {
        let layout = self.layout.clone();
        for g in std::mem::take(&mut self.woken) {
            for &b in layout.bodies.of(g as usize) {
                if !std::mem::replace(&mut self.within[b as usize], true) {
                    self.bodies.push(b);
                }
            }
            self.joints.extend_from_slice(self.links.of(g as usize));
        }
        self.bodies.sort_unstable();
        self.joints.sort_unstable();
        self.joints.dedup();
        self.idle_pairs = layout.pairs.iter().zip(&self.awake).filter(|(_, a)| !**a).map(|(p, _)| *p as usize).sum();
    }
    /// Put the lists in order for a tick.
    pub(in crate::physics) fn refresh(&mut self) {
        self.settle();
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.gather();
        let group = |b: u32| self.layout.group[b as usize] as usize;
        let events = (0u32..).zip(&self.owners).filter(|(_, o)| self.awake[group(**o)]);
        self.events = events.map(|(k, _)| k).collect();
        let manifolds = (0u32..).zip(&self.manifold_owners).filter(|(_, o)| self.awake[group(**o)]);
        self.manifolds = manifolds.map(|(k, _)| k).collect();
    }
    /// The entries of the bodies that take part, in order.
    pub(in crate::physics) fn entries<'w>(&self, world: &'w BTreeMap<String, Entry>) -> Vec<(&'w String, &'w Entry)> {
        if self.bodies.len() * 8 > world.len() {
            return world.iter().zip(&self.within).filter(|(_, w)| **w).map(|(e, _)| e).collect();
        }
        let find = |&b: &u32| world.get_key_value(self.layout.ids.get(b as usize)).expect("a known body");
        self.bodies.iter().map(find).collect()
    }
    /// Run `f` on the same entries, to change them.
    pub(super) fn each_mut(&self, world: &mut BTreeMap<String, Entry>, mut f: impl FnMut(&mut Entry)) {
        if self.bodies.len() * 8 > world.len() {
            world.values_mut().zip(&self.within).filter(|(_, w)| **w).for_each(|(e, _)| f(e));
            return;
        }
        for &b in &self.bodies {
            f(world.get_mut(self.layout.ids.get(b as usize)).expect("a known body"));
        }
    }
    /// List what a moving body reaches of the rest: every body whose bounds meet
    /// `bounds`, and static ones a little farther away, which come next.
    pub(super) fn reach(&self, bounds: Bounds, farther: f64, out: &mut Vec<u32>) {
        let before = out.len();
        self.layout.visit(bounds, &mut |b| {
            if !self.within[b as usize] {
                out.push(b);
            }
        });
        if out.len() > before {
            self.layout.visit(bounds.grow(farther), &mut |b| {
                if !self.within[b as usize] && self.layout.group[b as usize] == NONE {
                    out.push(b);
                }
            });
        }
    }
    /// Take the events of the bodies that took part out of the list of all.
    pub(super) fn take_events(&self, all: &mut [ContactEvent]) -> Vec<ContactEvent> {
        let empty = || ContactEvent {
            a: String::new(),
            b: String::new(),
            phase: ContactPhase::End,
            sensor: false,
            point: [0.; 3],
            normal: [0.; 3],
            penetration: 0.,
            impulse: 0.,
            tangent_impulse: 0.,
            closing_speed: 0.,
            tangent_speed: 0.,
            part_a: None,
            part_b: None,
            surface_a: None,
            surface_b: None,
        };
        self.events.iter().map(|&k| std::mem::replace(&mut all[k as usize], empty())).collect()
    }
    /// Put the new events in their place. `owners` holds a body that can move
    /// for each, as an index into the bodies that took part. When the pairs are
    /// the same as before, so are their places.
    pub(super) fn put_events(&mut self, all: &mut Vec<ContactEvent>, new: Vec<ContactEvent>, owners: &[u32], same: bool) {
        if same {
            for (&k, event) in self.events.iter().zip(new) {
                all[k as usize] = event;
            }
            return;
        }
        let events = std::mem::take(&mut self.events);
        let mut taken = events.iter().copied().peekable();
        let old = std::mem::take(all);
        let known = std::mem::take(&mut self.owners);
        let idle = (0u32..).zip(old.into_iter().zip(known));
        let mut idle = idle.filter(|(k, _)| taken.next_if_eq(k).is_none()).map(|(_, e)| e).peekable();
        for (event, &owner) in new.into_iter().zip(owners) {
            while let Some((e, o)) = idle.next_if(|(e, _)| (&e.a, &e.b) < (&event.a, &event.b)) {
                all.push(e);
                self.owners.push(o);
            }
            self.events.push(all.len() as u32);
            all.push(event);
            self.owners.push(self.bodies[owner as usize]);
        }
        for (e, o) in idle {
            all.push(e);
            self.owners.push(o);
        }
    }
    /// Note a body for every event of the world, after groups were found.
    pub(super) fn own(&mut self, owners: Vec<u32>) {
        self.owners = owners;
        self.stale = true;
    }
    pub(super) fn owners(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.owners)
    }
    /// Take the cached manifolds of the bodies that took part out of the list of all.
    pub(super) fn take_manifolds(&self, all: &mut [CachedManifold]) -> Vec<CachedManifold> {
        let empty = || CachedManifold {
            a: String::new(),
            b: String::new(),
            normal: [0.; 3],
            points: vec![],
        };
        self.manifolds.iter().map(|&k| std::mem::replace(&mut all[k as usize], empty())).collect()
    }
    /// Put the new cached manifolds in their place, preserving canonical sorted order.
    pub(super) fn put_manifolds(
        &mut self,
        all: &mut Vec<CachedManifold>,
        new: Vec<CachedManifold>,
        owners: &[u32],
        same: bool,
    ) {
        if same {
            for (&k, m) in self.manifolds.iter().zip(new) {
                all[k as usize] = m;
            }
            return;
        }
        let manifolds = std::mem::take(&mut self.manifolds);
        let mut taken = manifolds.iter().copied().peekable();
        let old = std::mem::take(all);
        let known = std::mem::take(&mut self.manifold_owners);
        let idle = (0u32..).zip(old.into_iter().zip(known));
        let mut idle = idle
            .filter(|(k, _)| taken.next_if_eq(k).is_none())
            .map(|(_, m)| m)
            .peekable();
        for (m, &owner) in new.into_iter().zip(owners) {
            while let Some((im, io)) = idle.next_if(|(im, _)| im.key() < m.key()) {
                all.push(im);
                self.manifold_owners.push(io);
            }
            self.manifolds.push(all.len() as u32);
            all.push(m);
            self.manifold_owners.push(self.bodies[owner as usize]);
        }
        for (im, io) in idle {
            all.push(im);
            self.manifold_owners.push(io);
        }
    }
    /// Note a body for every cached manifold of the world, after groups were found.
    pub(super) fn own_manifolds(&mut self, owners: Vec<u32>) {
        self.manifold_owners = owners;
        self.stale = true;
    }
    pub(super) fn take_manifold_owners(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.manifold_owners)
    }
    /// How much a tick goes through even when all rest.
    #[cfg(test)]
    pub(in crate::physics) fn size(&self) -> usize {
        self.awake.len() + self.layout.trees.iter().map(|tree| tree.numbers.len()).sum::<usize>()
    }
    #[cfg(test)]
    pub(in crate::physics) fn leaves_out(&self, id: &str) -> bool {
        let busy = |g: u32| g != NONE && self.awake[g as usize];
        self.layout.ids.find(id).is_some_and(|b| !self.within[b] && !busy(self.layout.group[b]))
    }
}
