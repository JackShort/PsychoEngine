//! Placements that the live cells of a streamed world add to the planner.
//! Every cell shares the models that the export packed once for all of them.
//! A placement is one small root record, made from the content the simulation
//! already holds, so it can neither arrive late nor appear twice. The rooms
//! it may take on the GPU are reserved when the scene opens. A placement that
//! finds none is left to the cell renderer's stand-ins.
use super::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use world::levels::cells::Cell;
use world::levels::stream::{Content, Live, Region};

/// Ticks over which a cell trades its distant boxes for its models, or back.
pub(crate) const HANDOVER: u32 = (world::HZ as u32 * 2) / 5;

/// Where a cell-owned root rests, in the frame of its own cell.
pub(super) struct Home {
    cell: Cell,
    rest: Mat4,
}
#[derive(Default)]
pub(super) struct Cells {
    /// Roots of the scene itself, which come first and never leave.
    pub shared: usize,
    key: Option<u64>,
    origin: Cell,
    /// Copies each model slot has room for.
    free: Vec<u32>,
    /// Placed pieces that still fit the largest instance buffer.
    pieces: usize,
    jobs: BTreeMap<(usize, usize), Vec<usize>>,
    tags: VecDeque<u32>,
    next: u32,
    /// Entities the planner draws. One that also holds a prop keeps the
    /// prop's kind and asset, which stay with the cell renderer.
    drawn: HashMap<String, Option<(String, Option<String>)>>,
    omitted: usize,
}

/// Handover progress in [0, 1] of a cell that changed state on `tick`.
pub(crate) fn handover(tick: u32, now: f32) -> f32 {
    ((now - tick as f32) / HANDOVER as f32).clamp(0., 1.)
}
/// Cells released so recently that their models still stand while the
/// distant boxes return.
pub(crate) fn leaving(live: &Live, now: u32) -> impl Iterator<Item = (Cell, u32)> + '_ {
    live.released.iter().filter(move |d| now.saturating_sub(d.tick) < HANDOVER && !live.contains(d.cell)).map(|d| (d.cell, d.tick))
}

struct Want {
    content: Arc<Content>,
    tree: (usize, usize),
    index: usize,
}
impl Want {
    fn entity(&self) -> &world::Entity {
        &self.content.entities[self.index]
    }
}

impl Cells {
    /// Reserve cluster rows and count the room that `catalog` sets aside.
    /// A clustered copy past `nodes` draws its coarsest mesh.
    pub(super) fn new(catalog: &Catalog, shared: usize, first_tag: u32, jobs: &mut Jobs) -> Result<Self, String> {
        let copies = catalog.copies()?;
        let mut out = Self {
            shared,
            next: first_tag,
            free: copies.iter().map(|c| c[1].min(u64::from(u32::MAX)) as u32).collect(),
            ..Default::default()
        };
        let groups: Vec<_> = catalog.hierarchy.iter().enumerate().filter(|(_, g)| out.free[g.slot as usize] > 0).collect();
        let placed = |f: &dyn Fn(&art::refinement::Group) -> usize| {
            catalog.hierarchy.iter().map(|g| copies[g.slot as usize][0] as usize * f(g)).sum::<usize>()
        };
        use art::refinement::{MAX_CUT_INDICES, MAX_PLACED_GROUPS, MAX_PLACED_NODES};
        let largest = catalog.hierarchy.iter().map(|g| g.capacity()).max().unwrap_or(0);
        let floor = |g: &art::refinement::Group| g.floor().min(g.capacity());
        // Every group gets an equal part of what the shared scene leaves.
        let share = groups.len().max(1);
        let rows = MAX_PLACED_GROUPS.saturating_sub(placed(&|_| 1)) / share;
        let nodes = MAX_PLACED_NODES.saturating_sub(placed(&|g| g.nodes.len())) / share;
        let floors = MAX_CUT_INDICES.saturating_sub(placed(&floor) + largest) / share;
        for (index, g) in groups {
            let most = rows.min(nodes / g.nodes.len().max(1)).min(floors / floor(g).max(1));
            let count = (out.free[g.slot as usize] as usize).min(most).max(1);
            out.jobs.insert((g.slot as usize, g.piece as usize), (0..count).map(|_| jobs.add(index, 0)).collect());
        }
        Ok(out)
    }
    /// Cap placed pieces by the largest instance buffer the device allows.
    pub(super) fn limit_pieces(&mut self, count: usize) {
        self.pieces = count
    }
    /// Whether the planner draws this package entry.
    pub(super) fn draws(&self, entity: &str, kind: &str, asset: Option<&str>) -> bool {
        match self.drawn.get(entity) {
            None => false,
            Some(None) => true,
            Some(Some(prop)) => !(prop.0 == kind && prop.1.as_deref() == asset),
        }
    }
    fn claim(&mut self, catalog: &Catalog, root: &mut Root) -> bool {
        let mut need = BTreeMap::<usize, u32>::new();
        let mut pieces = 0;
        for part in &root.parts {
            *need.entry(part.slot).or_default() += 1;
            pieces += catalog.models[part.slot].pieces.len();
        }
        if pieces > self.pieces || need.iter().any(|(&slot, &n)| self.free[slot] < n) {
            return false;
        }
        self.pieces -= pieces;
        for (slot, n) in need {
            self.free[slot] -= n;
        }
        for part in root.parts.iter_mut().filter(|p| !p.viewmodel) {
            let rows: Vec<_> = (0..catalog.models[part.slot].pieces.len())
                .map(|piece| self.jobs.get_mut(&(part.slot, piece)).and_then(Vec::pop))
                .collect();
            if rows.iter().any(Option::is_some) {
                part.cluster_jobs = rows;
            }
        }
        root.tag = self.tags.pop_front().unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        });
        true
    }
    fn release(&mut self, catalog: &Catalog, root: Root) {
        self.tags.push_back(root.tag);
        for part in root.parts {
            self.free[part.slot] += 1;
            self.pieces += catalog.models[part.slot].pieces.len();
            for (piece, job) in part.cluster_jobs.into_iter().enumerate() {
                if let Some(job) = job {
                    self.jobs.get_mut(&(part.slot, piece)).expect("reserved cluster rows").push(job);
                }
            }
        }
    }
    pub(super) fn report(&self, roots: usize) -> Value {
        json!({"placements":roots-self.shared,"standIns":self.omitted,"free":self.free.iter().map(|&n|u64::from(n)).sum::<u64>()})
    }
}

impl Planner {
    /// Match the cell-owned roots to the live set. A root keeps its motion and
    /// detail history for as long as its entity stays, and across a change of
    /// the frame origin. Returns whether anything changed.
    pub(super) fn sync_cells(&mut self, project: &Project, manifest: &Manifest, region: &Region, live: &Live, tick: u32) -> Result<bool, String> {
        let catalog = &manifest.visuals;
        if catalog.cells.is_empty() {
            return Ok(false);
        }
        let leaving: Vec<Cell> = leaving(live, tick).map(|v| v.0).collect::<BTreeSet<_>>().into_iter().collect();
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&region.key, &leaving).hash(&mut h);
            h.finish()
        };
        if self.cells.key == Some(key) {
            return Ok(false);
        }
        let w = &region.world;
        let mut wants: Vec<Want> = vec![];
        let mut seen = HashSet::<String>::new();
        let mut add = |content: &Arc<Content>, tree: (usize, usize)| {
            for index in tree.0..tree.1 {
                let e = &content.entities[index];
                if e.components.visual.is_some() && seen.insert(e.id.clone()) {
                    wants.push(Want { content: content.clone(), tree, index });
                }
            }
        };
        for cell in live.cells() {
            let content = w.content(cell)?;
            for &tree in &content.trees {
                if live.absent.binary_search(&content.entities[tree.0].id).is_err() {
                    add(&content, tree)
                }
            }
        }
        for id in &live.visitors {
            let Some(cell) = w.home(id) else { continue };
            let content = w.content(cell)?;
            if let Some(&tree) = content.trees.iter().find(|t| content.entities[t.0].id == *id) {
                add(&content, tree)
            }
        }
        for &cell in leaving.iter().filter(|&&c| w.cached(c)) {
            let content = w.content(cell)?;
            for &tree in &content.trees {
                let root = &content.entities[tree.0];
                if !movable(root, |_| None) {
                    add(&content, tree)
                }
            }
        }
        let size = f64::from(w.size());
        let offset = |c: Cell, from: Cell| {
            Vec3::from_array(std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(from[i])) as f64 * size) as f32))
        };
        let shift = Mat4::from_translation(offset(self.cells.origin, live.origin));
        let moved = self.cells.key.is_some() && self.cells.origin != live.origin;
        let mut old: HashMap<String, Root> = self.roots.drain(self.cells.shared..).map(|r| (r.id.clone(), r)).collect();
        let gone: Vec<String> = old.keys().filter(|id| !seen.contains(*id)).cloned().collect();
        for id in gone {
            if let Some(root) = old.remove(&id) {
                self.cells.release(catalog, root)
            }
        }
        self.cells.drawn.clear();
        self.cells.omitted = 0;
        for want in &wants {
            let e = want.entity();
            let root = match old.remove(&e.id) {
                Some(mut root) => {
                    if moved {
                        for part in &mut root.parts {
                            for m in &mut part.previous {
                                *m = shift * *m;
                            }
                        }
                    }
                    Some(root)
                }
                None => match self.cell_root(project, manifest, want) {
                    Ok(mut root) => self.cells.claim(catalog, &mut root).then_some(root),
                    Err(_) => None,
                },
            };
            let Some(mut root) = root else {
                self.cells.omitted += 1;
                continue;
            };
            if let Some(home) = &root.home {
                root.fallback = Mat4::from_translation(offset(home.cell, live.origin)) * home.rest;
            }
            let prop = e.components.prop.as_ref().map(|p| (p.kind.clone(), p.asset.clone()));
            self.cells.drawn.insert(root.id.clone(), prop);
            self.roots.push(root);
        }
        self.cells.key = Some(key);
        self.cells.origin = live.origin;
        Ok(true)
    }

    fn cell_root(&self, project: &Project, manifest: &Manifest, want: &Want) -> Result<Root, String> {
        let content = &want.content;
        let tree = &content.entities[want.tree.0..want.tree.1];
        let entity = want.entity();
        let visual = entity.components.visual.as_ref().ok_or("missing cell visual")?;
        let by_id = |id: &str| tree.iter().find(|e| e.id == id);
        let anchor = placement::Anchor::resolve(entity, by_id, |x, z| content.ground.height(x, z))?;
        let mut root = Root {
            id: entity.id.clone(),
            tag: 0,
            movable: anchor.controller.is_some() && movable(entity, by_id),
            controller: anchor.controller,
            relative: anchor.relative,
            fallback: anchor.fallback,
            visible: anchor.visible,
            home: Some(Home { cell: content.cell, rest: anchor.fallback }),
            parts: vec![],
        };
        let rtt: BTreeMap<&str, u32> = self.rtt_slots.iter().map(|(k, &v)| (k.as_str(), v)).collect();
        let mut slots = |v: &Visual| manifest.visuals.cells.get(&v.geometry_key()).map(|c| c.slot);
        root.attach(visual, project, &mut None, manifest, &rtt, &mut slots, Mat4::IDENTITY, 1., true, true, false, false, true, "Visual")?;
        Ok(root)
    }
}
