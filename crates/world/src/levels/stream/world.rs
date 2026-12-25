//! The immutable source directory of a streamed world. It maps every cell to
//! its authored roots and stamps and samples the global ground lattice. A
//! cell's content is derived on first use and cached. The cache holds only
//! pure functions of the catalog, so a cold or warm cache yields the same run.
use super::*;
use crate::{Entity, Terrain};
use std::{collections::HashMap, sync::Mutex};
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
    pub(super) sequences: crate::cutscene::Programs,
    pub(super) named: Map<Cell, String>,
    /// Layers of the named cells outside the extent, by column.
    outside: Map<[i32; 2], Vec<i32>>,
    /// Lowest and highest layer with a cell.
    layers: [i32; 2],
    roots: Map<Cell, Vec<Root>>,
    pub(super) shared: Vec<usize>,
    /// Shared roots that would have no pose, although their tree holds something that has a place.
    pub(super) scenery: Set<usize>,
    /// Where each authored actor of the whole world belongs.
    homes: HashMap<String, Cell>,
    stamped: Set<String>,
    cache: Mutex<Map<Cell, Arc<Content>>>,
    /// The bodies of the cells nearby, see `bodies`.
    bodies: Mutex<Map<Cell, Bodies>>,
    /// Shared derived data for every region of this world.
    pub(super) memo: Mutex<content::Memo>,
    pub(super) cooked: cooked::Catalog,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) shelf: Option<Arc<dyn kept::Shelf>>,
    /// Digests of the terrains of `project`, by address.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) terrains: Mutex<Map<usize, blake3::Hash>>,
    pub(super) queue: Mutex<warm::Queue>,
    /// Cached region ground patch by `(origin, span)`. Pure function of catalog.
    pub(super) ground_cache: Mutex<Option<(Cell, u32, Terrain)>>,
    /// Quads of the lattice under bodies past the live ground, `QUADS` x `QUADS` by place.
    quads: Mutex<Vec<Option<Quad>>>,
    /// Cached last built region for incremental live-set updates. Pure function of `(world, live)`.
    pub(super) region_cache: Mutex<Option<region::CachedRegion>>,
    /// Milliseconds the warm worker waits before each cell. Tests and tools.
    pub delay: std::sync::atomic::AtomicU32,
}
const QUADS: usize = 32;
/// The first corner and stratum of a quad, with its samples as `World::quad` gives them.
type Quad = (([i64; 2], i32), [i16; 4]);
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
    c.driver.is_some() || c.body.is_some() || !c.plugin_data.is_empty()
}
/// True for anything a player can see or hear at its place, or an NPC can use there.
fn placed(e: &crate::Components) -> bool {
    e.visual.is_some()
        || e.light.is_some()
        || e.emitter.is_some()
        || e.decal.is_some()
        || e.bend_volume.is_some()
        || e.render_target.is_some()
        || e.spot.is_some()
}
/// True for anything that can leave its authored cell.
pub(super) fn mobile(e: &crate::Components) -> bool {
    e.driver.is_some() || e.body.as_ref().is_some_and(|b| b.kind != crate::BodyKind::Static)
}

/// The highest of `layers` up to `layer`, or else the lowest.
pub fn topmost(layers: impl Iterator<Item = i32>, layer: i32) -> Option<i32> {
    layers.max_by_key(|&l| if l <= layer { (true, l) } else { (false, l.saturating_neg()) })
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
            sequences: crate::cutscene::programs(&p),
            named: grid.origins.iter().map(|(k, &v)| (v, k.clone())).collect(),
            outside: Map::new(),
            layers: [0; 2],
            tiles: grid.terrain.unwrap_or_default(),
            roots: Map::new(),
            shared: vec![],
            scenery: Set::new(),
            homes: HashMap::new(),
            stamped: stream.stamps.iter().map(|s| s.id.clone()).collect(),
            cache: Mutex::new(Map::new()),
            bodies: Mutex::new(Map::new()),
            memo: Mutex::new(content::Memo::default()),
            cooked: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            shelf: kept::shelf(),
            #[cfg(not(target_arch = "wasm32"))]
            terrains: Default::default(),
            queue: Mutex::new(warm::Queue::default()),
            ground_cache: Mutex::new(None),
            quads: Mutex::new(vec![None; QUADS * QUADS]),
            region_cache: Mutex::new(None),
            delay: Default::default(),
            owners: layout.owners.clone(),
            project: p.clone(),
            levels: c.clone(),
            stream,
            grid,
        };
        let extent = world.stream.extent.as_ref();
        for c in world.named.keys().filter(|&&c| !extent.is_some_and(|e| e.contains(c))) {
            world.outside.entry([c[0], c[2]]).or_default().push(c[1]);
        }
        let held = extent.map(|e| [e.min[1], e.max[1]]);
        world.layers = world.named.keys().map(|c| [c[1]; 2]).chain(held).reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]).unwrap_or([0; 2]);
        for (i, e) in entities.iter().enumerate() {
            if e.parent.is_some() {
                continue;
            }
            if stamp::home(&e.id).is_some_and(|_| world.stamped.contains(e.id.split('.').next().unwrap_or(""))) {
                return Err(format!("{}: authored IDs cannot use a stamp's ID pattern", e.id));
            }
            let Some(owner) = &layout.owners[&e.id] else {
                let members = tree(i);
                let posed = actor(e) || (sg && members.len() > 1);
                if !posed && members.iter().any(|&k| placed(&entities[k].components)) {
                    world.scenery.insert(i);
                }
                world.shared.extend(members);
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
    /// Move the discs of shared `Collider`s to where they stand in a frame that has moved by `shift`.
    pub(crate) fn place_shared_discs(&self, nav: &mut crate::Navigation, shift: [f32; 3]) {
        let p = &self.project;
        // Only the queries of a scripted runtime read discs next to a walk mesh.
        if p.game.play.as_ref().is_some_and(|v| v.navigation.is_some() && v.sdk.is_none()) {
            return;
        }
        let all = self.shared.iter().map(|&i| &p.scene.entities[i]);
        let ours = all.filter(|e| e.components.collider.is_some()).collect::<Vec<_>>();
        for discs in [&mut nav.solids, &mut nav.sensors] {
            discs.retain(|d| ours.iter().all(|e| e.id != d.id));
        }
        let at = |e: &Entity| std::array::from_fn(|i| p.position(e)[i] + shift[i]);
        nav.add_discs(ours.iter().map(|&e| (e, at(e))));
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
    /// The layer whose ground an eye at `at`, measured from `origin`, stands
    /// above. The lowest layer of the world when it is below all of them.
    pub fn layer_under(&self, origin: Cell, at: [f32; 3]) -> i32 {
        /// An eye that dips into a slope stays on its layer.
        const SLACK: f64 = 1.;
        let [low, high] = self.layers;
        if low == high || at.iter().any(|v| !v.is_finite()) {
            return low;
        }
        let size = f64::from(self.grid.size);
        let [x, y, z]: [f64; 3] = std::array::from_fn(|i| f64::from(origin[i]) * size + f64::from(at[i]));
        let sample = |v: f64| (v / size * f64::from(self.tiles.segments)).round() as i64;
        // No sample of the lattice lies deeper than an i16 of centimetres.
        let top = ((y + SLACK + 327.68) / size).floor().clamp(f64::from(low), f64::from(high)) as i32;
        (low + 1..=top)
            .rev()
            .find(|&l| f64::from(l) * size + f64::from(self.lattice(sample(x), sample(z), l)) * 0.01 <= y + SLACK)
            .unwrap_or(low)
    }
    /// The layer that shows its ground at a column to an eye above `layer`:
    /// the first with a cell from there down, or else the first above.
    pub fn shown(&self, x: i32, z: i32, layer: i32) -> Option<i32> {
        let extent = self.stream.extent.as_ref().filter(|e| e.contains([x, e.min[1], z]));
        let near = extent.map(|e| layer.clamp(e.min[1], e.max[1]));
        let more = self.outside.get(&[x, z]).into_iter().flatten().copied();
        topmost(near.into_iter().chain(more), layer)
    }
    /// Pages with cells that `shown` selects, up to `reach` cells away.
    pub fn shown_pages(&self, focus: Cell, reach: i32, layer: i32) -> Set<([i32; 2], i32)> {
        let page = |c: Cell| super::far::page_of(c).0;
        let first = page([focus[0].saturating_sub(reach), 0, focus[2].saturating_sub(reach)]);
        let last = page([focus[0].saturating_add(reach), 0, focus[2].saturating_add(reach)]);
        let mut out = Set::new();
        if let Some(e) = &self.stream.extent {
            let (a, b) = (page(e.min), page(e.max));
            for z in first[1].max(a[1])..=last[1].min(b[1]) {
                for x in first[0].max(a[0])..=last[0].min(b[0]) {
                    out.insert(([x, z], layer.clamp(e.min[1], e.max[1])));
                }
            }
        }
        for &[x, z] in self.outside.keys() {
            let p = page([x, 0, z]);
            if (0..2).all(|i| (first[i]..=last[i]).contains(&p[i]))
                && let Some(l) = self.shown(x, z, layer)
            {
                out.insert((p, l));
            }
        }
        out
    }
    pub fn name(&self, c: Cell) -> String {
        self.named.get(&c).cloned().unwrap_or_else(|| name(c))
    }
    /// Authored or stamped home cell of a cell-owned actor.
    pub fn home(&self, id: &str) -> Option<Cell> {
        self.homes.get(id).copied().or_else(|| self.stamped_home(id))
    }
    fn stamped_home(&self, id: &str) -> Option<Cell> {
        // Reading the cell takes much longer than this look.
        if !self.stamped.contains(id.split('.').next()?) {
            return None;
        }
        stamp::home(id).filter(|&c| self.exists(c))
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
    /// The samples of `lattice` at `at` and one step on along x, z and both.
    /// Kept for who asks for the same ones again and again, as contacts do.
    pub(crate) fn quad(&self, at: [i64; 2], stratum: i32) -> [i16; 4] {
        let slot = at.map(|g| g.rem_euclid(QUADS as i64) as usize);
        let slot = slot[1] * QUADS + slot[0];
        if let Some((key, quad)) = self.quads.lock().unwrap()[slot]
            && key == (at, stratum)
        {
            return quad;
        }
        let quad = [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[i, j]| self.lattice(at[0] + i, at[1] + j, stratum));
        self.quads.lock().unwrap()[slot] = Some(((at, stratum), quad));
        quad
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
        let result = self.patch(origin, span)?;
        if span > 1 {
            *self.ground_cache.lock().unwrap() = Some((origin, span, result.clone()));
        }
        Ok(result)
    }
    /// The ground of another `layer` of cells, or of more cells than are live, in the frame of
    /// `origin`: up to `reach` cells to each side, or as many as a patch can have.
    pub fn ground_of(&self, origin: Cell, layer: i32, reach: u32) -> Result<Terrain> {
        let most = (510 / self.tiles.segments - 1) / 2;
        let mut result = self.patch([origin[0], layer, origin[2]], 2 * reach.min(most) + 1)?;
        if let Some(patch) = &mut result.cell_patch {
            patch.lift = ((i64::from(layer) - i64::from(origin[1])) * i64::from(self.grid.size)) as f32;
        }
        Ok(result)
    }
    fn patch(&self, origin: Cell, span: u32) -> Result<Terrain> {
        let base = self.project.game.terrain();
        let mut result = self.source(origin).map_or_else(|| base.clone(), |(_, t)| t.clone());
        result.paths.clear();
        result.surfaces = None;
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
    /// Content of a cell for a look from afar. It is derived again unless the
    /// simulation holds it, so a wide view does not fill the cache.
    pub fn glimpse(&self, c: Cell) -> Result<Arc<Content>> {
        let held = self.cache.lock().unwrap().get(&c).cloned();
        held.map_or_else(|| Content::new(self, c).map(Arc::new), Ok)
    }
    /// The bodies of a cell as physics takes them, each at the place of its entity in the content.
    /// A mesh among them takes long to make. They never change, so every run and every visit shares
    /// them. `None` stands for an entity without a body and for a body that physics refuses.
    pub(super) fn bodies(&self, content: &Content) -> Bodies {
        if let Some(made) = self.bodies.lock().unwrap().get(&content.cell) {
            return made.clone();
        }
        let make = |e: &Entity| crate::physics::SharedBody::new(e.components.body.clone()?).ok();
        let made = content.entities.iter().map(make).collect::<Bodies>();
        self.bodies.lock().unwrap().entry(content.cell).or_insert(made).clone()
    }
    pub(super) fn has_bodies(&self, c: Cell) -> bool {
        self.bodies.lock().unwrap().contains_key(&c)
    }
    /// Forget the bodies of cells further than `keep` from `around`. Those in use stay with their run.
    pub(super) fn trim_bodies(&self, around: Cell, keep: u32) {
        self.bodies.lock().unwrap().retain(|&c, _| cells::distance(c, around) <= keep);
    }
    pub fn cached(&self, c: Cell) -> bool {
        self.cache.lock().unwrap().contains_key(&c)
    }
    /// Keep cached content within `keep` cells of `around`.
    pub fn trim(&self, around: Cell, keep: u32) {
        self.cache.lock().unwrap().retain(|&c, _| cells::distance(c, around) <= keep);
        self.memo.lock().unwrap().trim(around, keep);
        self.trim_bodies(around, keep);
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

pub(super) type Bodies = Arc<[Option<crate::physics::SharedBody>]>;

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
    /// Index of each root that can leave the cell.
    pub(super) movers: Vec<usize>,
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
        let movers = trees.iter().map(|t| t.0).filter(|&i| mobile(&entities[i].components)).collect();
        let ground = w.ground(c, 1)?;
        let out = Self { cell: c, name: w.name(c), entities, trees, actors, movers, ground };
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
