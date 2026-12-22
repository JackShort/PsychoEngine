//! The immutable source directory of a streamed world. It maps every cell to
//! its authored roots and stamps and samples the global ground lattice. A
//! cell's content is derived on first use and cached. The cache holds only
//! pure functions of the catalog, so a cold or warm cache yields the same run.
use super::*;
use crate::{Entity, Terrain};
use std::sync::Mutex;
use window::Tiles;

#[derive(Clone, Debug)]
struct Root {
    tree: Vec<usize>,
    local: [f32; 3],
}

pub struct World {
    pub project: Arc<Project>,
    pub levels: super::super::Config,
    pub grid: Grid,
    pub stream: Config,
    pub tiles: Tiles,
    pub owners: Map<String, Option<String>>,
    pub initial: Cell,
    pub(super) named: Map<Cell, String>,
    roots: Map<Cell, Vec<Root>>,
    pub(super) shared: Vec<usize>,
    homes: Map<String, Cell>,
    stamped: Set<String>,
    cache: Mutex<Map<Cell, Arc<Content>>>,
    /// Shared derived data for every region of this world.
    pub(super) memo: Mutex<content::Memo>,
    pub(super) cooked: cooked::Catalog,
    pub(super) queue: Mutex<warm::Queue>,
    /// Cached region ground patch by `(origin, span)`. Pure function of catalog.
    pub(super) ground_cache: Mutex<Option<(Cell, u32, Terrain)>>,
    /// Cached last built region for incremental live-set updates. Pure function of `(world, live)`.
    pub(super) region_cache: Mutex<Option<region::CachedRegion>>,
    /// Milliseconds the warm worker waits before each cell. Tests and tools.
    pub delay: std::sync::atomic::AtomicU32,
}
impl std::fmt::Debug for World {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("World")
            .field("size", &self.grid.size)
            .field("named", &self.named.len())
            .field("extent", &self.stream.extent)
            .finish()
    }
}
pub(super) fn actor(e: &Entity) -> bool {
    let c = &e.components;
    c.driver.is_some() || c.body.is_some() || !c.extensions.is_empty()
}
/// True for anything that can leave its authored cell.
pub(super) fn mobile(e: &crate::Components) -> bool {
    e.driver.is_some() || e.body.as_ref().is_some_and(|b| b.kind != crate::BodyKind::Static)
}

impl World {
    pub fn new(p: Arc<Project>) -> Result<Self> {
        let c = config(&p).ok_or("project has no levels")?.clone();
        let grid = c.cells.clone().ok_or("streaming needs a cell grid")?;
        let stream = grid.stream.clone().ok_or("missing cells.stream")?;
        let layout = Layout::new(&p, &c)?;
        let sg = p.uses_scene_graph();
        let entities = &p.scene.entities;
        let mut children = Map::<&str, Vec<usize>>::new();
        for (i, e) in entities.iter().enumerate() {
            if let Some(id) = e.parent.as_deref() {
                children.entry(id).or_default().push(i);
            }
        }
        let tree = |root: usize| {
            let mut t = vec![root];
            let mut k = 0;
            while let Some(&i) = t.get(k) {
                if let Some(kids) = children.get(entities[i].id.as_str()) {
                    t.extend_from_slice(kids)
                }
                k += 1;
            }
            t
        };
        let mut world = Self {
            initial: grid.origins[&c.initial],
            named: grid.origins.iter().map(|(k, &v)| (v, k.clone())).collect(),
            tiles: grid.terrain.unwrap_or_default(),
            roots: Map::new(),
            shared: vec![],
            homes: Map::new(),
            stamped: stream.stamps.iter().map(|s| s.id.clone()).collect(),
            cache: Mutex::new(Map::new()),
            memo: Mutex::new(content::Memo::default()),
            cooked: Default::default(),
            queue: Mutex::new(warm::Queue::default()),
            ground_cache: Mutex::new(None),
            region_cache: Mutex::new(None),
            delay: Default::default(),
            owners: layout.owners.clone(),
            project: p.clone(),
            levels: c.clone(),
            stream,
            grid,
        };
        for (i, e) in entities.iter().enumerate() {
            if e.parent.is_some() {
                continue;
            }
            if stamp::home(&e.id).is_some_and(|_| world.stamped.contains(e.id.split('.').next().unwrap_or(""))) {
                return Err(format!("{}: authored IDs cannot use a stamp's ID pattern", e.id));
            }
            let Some(owner) = &layout.owners[&e.id] else {
                world.shared.extend(tree(i));
                continue;
            };
            let (cell, local) = match layout.placed.get(&e.id) {
                Some(at) => (at.cell, at.local),
                None => (world.cell(owner).ok_or_else(|| format!("{}: unknown owner {owner}", e.id))?, e.components.transform.translation),
            };
            if !world.exists(cell) {
                return Err(format!("{} lies in cell {cell:?}, outside the streamed world", e.id));
            }
            let members = tree(i);
            let root_is_actor = actor(e) || (sg && members.len() > 1);
            if root_is_actor {
                world.homes.insert(e.id.clone(), cell);
            }
            for &child_idx in &members[1..] {
                let child = &entities[child_idx];
                if sg || actor(child) {
                    world.homes.insert(child.id.clone(), cell);
                }
            }
            world.roots.entry(cell).or_default().push(Root { tree: members, local });
        }
        Ok(world)
    }
    pub fn size(&self) -> u32 {
        self.grid.size
    }
    /// Address of a named or implicit cell.
    pub fn cell(&self, name: &str) -> Option<Cell> {
        self.grid.origins.get(name).copied().or_else(|| parse(name).filter(|&c| self.exists(c)))
    }
    /// Every cell of the world: the extent, then named cells outside it.
    pub fn count(&self) -> u64 {
        let outside = self.named.keys().filter(|&&c| !self.stream.extent.as_ref().is_some_and(|e| e.contains(c))).count();
        self.stream.extent.as_ref().map_or(0, Extent::volume) + outside as u64
    }
    /// The `i`th cell in catalogue order: extent rows by y, z, x.
    pub fn nth(&self, i: u64) -> Option<Cell> {
        let inside = self.stream.extent.as_ref().map_or(0, Extent::volume);
        if i < inside {
            let e = self.stream.extent.as_ref()?;
            let w = |k: usize| (i64::from(e.max[k]) - i64::from(e.min[k]) + 1) as u64;
            let (x, z) = (w(0), w(2));
            return Some([e.min[0] + (i % x) as i32, e.min[1] + (i / (x * z)) as i32, e.min[2] + (i / x % z) as i32]);
        }
        self.named.keys().filter(|&&c| !self.stream.extent.as_ref().is_some_and(|e| e.contains(c))).nth((i - inside) as usize).copied()
    }
    pub fn exists(&self, c: Cell) -> bool {
        self.named.contains_key(&c) || self.stream.extent.as_ref().is_some_and(|e| e.contains(c))
    }
    pub fn name(&self, c: Cell) -> String {
        self.named.get(&c).cloned().unwrap_or_else(|| name(c))
    }
    /// Authored or stamped home cell of a cell-owned actor.
    pub fn home(&self, id: &str) -> Option<Cell> {
        self.homes.get(id).copied().or_else(|| {
            let cell = stamp::home(id)?;
            (self.stamped.contains(id.split('.').next()?) && self.exists(cell)).then_some(cell)
        })
    }
    /// Terrain source of a cell: a named scene's override or the base.
    pub fn source(&self, c: Cell) -> Option<(&str, &Terrain)> {
        if let Some(name) = self.named.get(&c) {
            let t = self.levels.scenes[name].terrain.as_ref().unwrap_or_else(|| self.project.game.terrain());
            return Some((name.as_str(), t));
        }
        let e = self.stream.extent.as_ref()?;
        e.contains(c).then(|| ("", self.project.game.terrain()))
    }
    /// One ground lattice sample, in signed centimetres. Identical to the
    /// matching sample of every region patch that contains it.
    pub fn lattice(&self, gx: i64, gz: i64, stratum: i32) -> i16 {
        let n = i64::from(self.tiles.segments);
        let step = self.grid.size as f32 / n as f32;
        let span = |g: i64| {
            let h = g + n / 2;
            let k = h.div_euclid(n);
            (k - i64::from(h.rem_euclid(n) == 0), k)
        };
        let (x0, x1) = span(gx);
        let (z0, z1) = span(gz);
        let mut sum = 0.;
        let mut count = 0;
        for dz in z0..=z1 {
            for dx in x0..=x1 {
                let (Ok(x), Ok(z)) = (i32::try_from(dx), i32::try_from(dz)) else { continue };
                let Some((_, t)) = self.source([x, stratum, z]) else { continue };
                sum += t.height((gx - dx * n) as f32 * step, (gz - dz * n) as f32 * step);
                count += 1;
            }
        }
        let h = if count == 0 { self.project.game.terrain().elevation } else { sum / count as f32 };
        self.tiles.finish(h, [gx, gz])
    }
    /// A ground patch of `span` x `span` cells around `origin`.
    pub fn ground(&self, origin: Cell, span: u32) -> Result<Terrain> {
        if span > 1 {
            if let Some((co, cs, ref t)) = *self.ground_cache.lock().unwrap()
                && co == origin
                && cs == span
            {
                return Ok(t.clone());
            }
        }
        let base = self.project.game.terrain();
        let mut result = self.source(origin).map_or_else(|| base.clone(), |(_, t)| t.clone());
        result.paths.clear();
        result.surfaces = None;
        result.hydrology = None;
        result.water = crate::Water::Dry;
        let label = self.name(origin);
        self.tiles.patch(
            base,
            self.grid.size,
            origin,
            span,
            &label,
            |c| self.source(c).map(|(n, t)| (if n.is_empty() { "base" } else { n }, t)),
            &mut result,
        )?;
        if span > 1 {
            *self.ground_cache.lock().unwrap() = Some((origin, span, result.clone()));
        }
        Ok(result)
    }
    /// Cached content of one cell. The first caller derives it.
    pub fn content(&self, c: Cell) -> Result<Arc<Content>> {
        if let Some(hit) = self.cache.lock().unwrap().get(&c) {
            return Ok(hit.clone());
        }
        let made = Arc::new(Content::new(self, c)?);
        let mut cache = self.cache.lock().unwrap();
        Ok(cache.entry(c).or_insert(made).clone())
    }
    pub fn cached(&self, c: Cell) -> bool {
        self.cache.lock().unwrap().contains_key(&c)
    }
    /// Keep cached content within `keep` cells of `around`.
    pub fn trim(&self, around: Cell, keep: u32) {
        self.cache.lock().unwrap().retain(|&c, _| cells::distance(c, around) <= keep);
        self.memo.lock().unwrap().trim(around, keep);
        if keep == 0 {
            *self.ground_cache.lock().unwrap() = None;
            *self.region_cache.lock().unwrap() = None;
        }
    }
    /// The authored root trees of every cell that has any.
    pub(super) fn authored_cells(&self) -> impl Iterator<Item = impl Iterator<Item = &[usize]>> {
        self.roots.values().map(|list| list.iter().map(|r| r.tree.as_slice()))
    }
    pub(super) fn authored(&self, c: Cell) -> impl Iterator<Item = (&[usize], [f32; 3])> {
        self.roots.get(&c).into_iter().flatten().map(|r| (r.tree.as_slice(), r.local))
    }
}

/// Everything a cell contributes, in cell-local metres.
pub struct Content {
    pub cell: Cell,
    pub name: String,
    /// Root trees in a stable order. A root's translation is cell-local and
    /// its Y is measured from the ground.
    pub entities: Vec<Entity>,
    /// Index of each root in `entities`, with the end of its tree.
    pub trees: Vec<(usize, usize)>,
    /// Root IDs with a Driver, Body, extensions, or Scene Graph children.
    pub actors: Vec<String>,
    /// A one-cell ground patch with a border, the same lattice as a region.
    pub ground: Terrain,
}
impl Content {
    fn new(w: &World, c: Cell) -> Result<Self> {
        let p = &w.project;
        let sg = p.uses_scene_graph();
        let mut entities = vec![];
        let mut trees = vec![];
        for (tree, local) in w.authored(c) {
            let start = entities.len();
            for (k, &i) in tree.iter().enumerate() {
                let mut e = p.scene.entities[i].clone();
                if k == 0 {
                    e.components.transform.translation = local;
                }
                entities.push(e);
            }
            trees.push((start, entities.len()));
        }
        let mut stamped = vec![];
        for s in &w.stream.stamps {
            if s.skip_initial && c == w.initial {
                continue;
            }
            s.entities(p, c, w.grid.size, &mut stamped);
        }
        let mut idx = 0;
        while idx < stamped.len() {
            let start = entities.len();
            entities.push(stamped[idx].clone());
            idx += 1;
            while idx < stamped.len() && stamped[idx].parent.is_some() {
                entities.push(stamped[idx].clone());
                idx += 1;
            }
            trees.push((start, entities.len()));
        }
        let actors = trees
            .iter()
            .filter_map(|&(start, end)| {
                let root = &entities[start];
                (actor(root) || (sg && end > start + 1)).then(|| root.id.clone())
            })
            .collect();
        let ground = w.ground(c, 1)?;
        let out = Self { cell: c, name: w.name(c), entities, trees, actors, ground };
        Ok(out)
    }
    pub fn root(&self, id: &str) -> Option<&Entity> {
        self.trees.iter().map(|&(i, _)| &self.entities[i]).find(|e| e.id == id)
    }
    /// Entities in the live region frame. Roots move from cell-local metres
    /// to the region origin. Children keep their parent-relative transforms.
    pub fn placed(&self, origin: Cell, size: u32, skip: &Set<String>) -> impl Iterator<Item = Entity> + '_ {
        let mut out = vec![];
        for &(i, end) in &self.trees {
            if skip.contains(&self.entities[i].id) {
                continue;
            }
            for (k, e) in self.entities[i..end].iter().enumerate() {
                let mut e = e.clone();
                if k == 0 {
                    e.components.transform.translation = place(self.cell, e.components.transform.translation, origin, size);
                }
                out.push(e);
            }
        }
        out.into_iter()
    }
    /// Cost estimate for the region budget.
    pub fn weight(&self) -> usize {
        self.entities.len()
    }
}
