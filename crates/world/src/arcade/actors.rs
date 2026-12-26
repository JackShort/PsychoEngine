//! The actors of a stage, and which of them is whose parent.
use super::{Cast, Driver};
use crate::{Entity, Transform};
use glam::Quat;
use std::sync::Arc;

/// What a stage keeps of an actor as it was made. Nothing of it depends on where the actor stands.
#[derive(Debug)]
struct Actor {
    id: String,
    name: String,
    tags: Vec<String>,
    driver: Driver,
}
impl Actor {
    fn new(e: &Entity) -> Self {
        Self {
            id: e.id.clone(),
            name: e.name.clone(),
            tags: e.tags.clone(),
            driver: e.components.driver.clone().unwrap_or_default(),
        }
    }
}

/// All actors of a stage by ID, each with its `Driver`, or an empty one. Copies share them.
#[derive(Clone, Debug, Default)]
pub struct Actors(Arc<Vec<Arc<Actor>>>, Arc<Vec<usize>>);

impl Actors {
    /// Those that a run of this project starts with.
    pub fn of(p: &crate::Project) -> Self {
        Self::new(&Cast::new(p.uses_scene_graph(), &p.scene.entities), &Self::default())
    }
    /// Those of a cast. `last` are the actors of another region of the same streamed world, where
    /// an ID always means the same actor, so what both have is taken over.
    pub(crate) fn new(cast: &Cast, last: &Self) -> Self {
        let mut last = last.0.iter().peekable();
        let list = cast.sorted.iter().map(|&(id, e)| {
            while last.next_if(|a| a.id.as_str() < id).is_some() {}
            last.next_if(|a| a.id == id).cloned().unwrap_or_else(|| Arc::new(Actor::new(e)))
        });
        let list: Vec<_> = list.collect();
        let recipients = list.iter().enumerate().filter_map(|(i, actor)| {
            (actor.driver.receive != Some(false)).then_some(i)
        }).collect();
        Self(Arc::new(list), Arc::new(recipients))
    }
    /// Skip explicitly silent drivers before walking the live pose tables.
    pub(crate) fn recipients(&self) -> impl Iterator<Item = (&String, &Driver)> {
        self.1.iter().map(|&i| (&self.0[i].id, &self.0[i].driver))
    }
    fn place(&self, id: &str) -> Option<usize> {
        self.0.binary_search_by(|a| a.id.as_str().cmp(id)).ok()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn get(&self, id: &str) -> Option<&Driver> {
        Some(&self.0[self.place(id)?].driver)
    }
    /// None for an ID that isn't an actor's.
    pub fn tags(&self, id: &str) -> &[String] {
        self.place(id).map_or(&[], |i| &self.0[i].tags)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Driver)> {
        self.0.iter().map(|a| (&a.id, &a.driver))
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|a| &a.id)
    }
    /// Looks up ascending IDs, like [`crate::shared::Along`]. Every call needs an ID after the one
    /// before.
    pub(crate) fn along<'a>(&'a self) -> impl FnMut(&str) -> Option<&'a Driver> {
        let mut rest = self.0.as_slice();
        move |id| {
            // A small number of drivers can be separated by entire blocks
            // of scenery. Stay linear for neighbours, skip long gaps.
            if rest.first().is_some_and(|a| a.id.as_str() < id) {
                if rest.get(8).is_some_and(|a| a.id.as_str() < id) {
                    rest = &rest[rest.partition_point(|a| a.id.as_str() < id)..];
                } else {
                    while rest.first().is_some_and(|a| a.id.as_str() < id) {
                        rest = &rest[1..];
                    }
                }
            }
            let (a, left) = rest.split_first()?;
            if a.id != id { return None }
            rest = left;
            Some(&a.driver)
        }
    }
}
impl std::ops::Index<&str> for Actors {
    type Output = Driver;
    fn index(&self, id: &str) -> &Driver {
        self.get(id).unwrap_or_else(|| panic!("no actor {id}"))
    }
}

/// Which actor is whose parent. The numbers are places in `actors`.
#[derive(Clone, Debug, Default)]
pub struct SceneHierarchy {
    pub enabled: bool,
    actors: Actors,
    /// The parent of every actor, or `NONE`.
    parents: Vec<u32>,
    /// How many have a parent.
    children: usize,
    /// The children of all actors, those of one together and in the order of the scene.
    kids: Vec<u32>,
    /// Where the children of each actor start in `kids`, and a last entry for the end.
    first: Vec<u32>,
    /// Every actor after its parent.
    order: Vec<u32>,
    /// Actors with a model and neither a `Driver` nor a `Body`, and where they
    /// were placed. A script may move one, but its model follows the nearest
    /// ancestor that has either, or stays.
    followers: Vec<(u32, Transform)>,
}
const NONE: u32 = u32::MAX;

impl SceneHierarchy {
    /// `actors` are those of the cast.
    pub(crate) fn new(enabled: bool, cast: &Cast, actors: &Actors) -> Self {
        let count = cast.sorted.len();
        let mut parents = vec![NONE; count];
        let mut first = vec![0u32; count + 1];
        // Most parents stand right before their first child, and siblings share theirs.
        let mut known: [Option<(&str, u32)>; 2] = [None; 2];
        for (e, &place) in cast.actors.iter().zip(&cast.places) {
            if let Some(id) = e.parent.as_deref() {
                let found = known.iter().flatten().find(|v| v.0 == id).copied();
                if let Some(above) = found.or_else(|| Some((id, cast.place(id)? as u32))) {
                    parents[place as usize] = above.1;
                    first[above.1 as usize + 1] += 1;
                    known[0] = Some(above);
                }
            }
            known[1] = Some((e.id.as_str(), place));
        }
        for i in 0..count {
            first[i + 1] += first[i];
        }
        let children = first[count] as usize;
        let mut kids = vec![0; children];
        let mut next = first.clone();
        for &place in &cast.places {
            let above = parents[place as usize];
            if above != NONE {
                let slot = &mut next[above as usize];
                kids[*slot as usize] = place;
                *slot += 1;
            }
        }
        let followers = cast.sorted.iter().enumerate().filter(|(_, (_, e))| {
            let c = &e.components;
            c.visual.is_some() && c.driver.is_none() && c.body.is_none()
        });
        let followers = followers.map(|(i, (_, e))| {
            let mut at = e.components.transform.clone();
            at.rotation = Quat::from_array(at.rotation).normalize().to_array();
            (i as u32, at)
        });
        let mut made =
            Self { enabled, actors: actors.clone(), parents, children, kids, first, order: vec![], followers: followers.collect() };
        made.order = made.sort(&cast.places);
        made
    }
    /// Every actor after its parent. The roots stay in the order of the scene.
    fn sort(&self, scene: &[u32]) -> Vec<u32> {
        let mut order = Vec::with_capacity(scene.len());
        // Children wait in a list, since a scene sets no limit to the depth.
        let mut next = vec![];
        for &root in scene.iter().filter(|&&i| self.parents[i as usize] == NONE) {
            next.push(root);
            while let Some(i) = next.pop() {
                order.push(i);
                next.extend(self.below(i).iter().rev());
            }
        }
        // Only parents in a loop are left.
        if order.len() < scene.len() {
            let mut visited = vec![false; scene.len()];
            order.iter().for_each(|&i| visited[i as usize] = true);
            for i in 0..scene.len() as u32 {
                next.push(i);
                while let Some(i) = next.pop() {
                    if !std::mem::replace(&mut visited[i as usize], true) {
                        order.push(i);
                        next.extend(self.below(i).iter().rev());
                    }
                }
            }
        }
        order
    }
    fn below(&self, i: u32) -> &[u32] {
        &self.kids[self.first[i as usize] as usize..self.first[i as usize + 1] as usize]
    }
    fn above(&self, i: u32) -> Option<u32> {
        Some(self.parents[i as usize]).filter(|&p| p != NONE)
    }
    fn place(&self, id: &str) -> Option<u32> {
        self.actors.place(id).map(|i| i as u32)
    }
    fn id(&self, i: u32) -> &String {
        &self.actors.0[i as usize].id
    }

    pub fn name(&self, id: &str) -> Option<&str> {
        Some(&self.actors.0[self.actors.place(id)?].name)
    }
    pub fn parent(&self, id: &str) -> Option<&String> {
        Some(self.id(self.above(self.place(id)?)?))
    }
    /// The direct children in the order of the scene.
    pub fn children(&self, id: &str) -> impl DoubleEndedIterator<Item = &String> {
        self.place(id).map_or(&[][..], |i| self.below(i)).iter().map(|&i| self.id(i))
    }
    /// How many actors have a parent. No way up or down is longer, unless it is a loop.
    pub fn depth_limit(&self) -> usize {
        self.children
    }
    /// All actors, every parent before its children.
    pub fn order(&self) -> impl Iterator<Item = &String> {
        self.order.iter().map(|&i| self.id(i))
    }
    /// Every actor that has a parent, with its parent. An actor comes after those above it.
    pub fn links(&self) -> impl Iterator<Item = (&String, &String)> {
        self.order.iter().filter_map(|&i| Some((self.id(i), self.id(self.above(i)?))))
    }
    /// See the field. The last value says whether it has a parent.
    pub fn followers(&self) -> impl Iterator<Item = (&String, &Transform, bool)> {
        self.followers.iter().map(|(i, at)| (self.id(*i), at, self.above(*i).is_some()))
    }
    pub fn is_descendant_of(&self, id: &str, ancestor: &str) -> bool {
        self.up(id).any(|i| self.id(i) == ancestor)
    }
    pub fn ancestors(&self, id: &str) -> Vec<String> {
        self.up(id).map(|i| self.id(i).clone()).collect()
    }
    /// The way up from an actor, without itself.
    fn up(&self, id: &str) -> impl Iterator<Item = u32> {
        let above = |i: u32| self.above(i);
        // Every step uses up a child, so more steps than children are a loop.
        std::iter::successors(self.place(id).and_then(above), move |&i| above(i)).take(self.children)
    }
    /// Every entity below `id` with its distance, each parent before its
    /// children. Without `max_depth` this is the whole tree.
    pub fn descendants(&self, id: &str, max_depth: Option<usize>) -> Vec<(String, usize)> {
        let limit = max_depth.unwrap_or(usize::MAX);
        let mut out = Vec::new();
        let mut next = Vec::new();
        let below = |i: u32, depth: usize, next: &mut Vec<_>| {
            if depth < limit {
                next.extend(self.below(i).iter().rev().map(|&k| (k, depth + 1)))
            }
        };
        if let Some(i) = self.place(id) {
            below(i, 0, &mut next);
        }
        while let Some((kid, depth)) = next.pop() {
            // Every entity is a child once, so more are a loop.
            if out.len() == self.children {
                break;
            }
            out.push((self.id(kid).clone(), depth));
            below(kid, depth, &mut next);
        }
        out
    }
}
