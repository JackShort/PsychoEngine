//! Placements that the live cells of a streamed world add to the planner.
//! Every cell shares the models that the export packed once for all of them.
//! A placement is one small root record, made from the content the simulation
//! already holds, so it can neither arrive late nor appear twice. The rooms
//! it may take on the GPU are reserved when the scene opens. A placement that
//! finds none is left to the cell renderer's stand-ins.
use super::*;
use crate::refinement::rows::Ledger;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use world::levels::cells::Cell;
use world::levels::stream::{Content, Live, Region};

/// Ticks over which a cell trades its distant boxes for its models, or back.
pub(crate) const HANDOVER: u32 = (world::HZ as u32 * 2) / 5;
/// Ticks that a live cell waits for all of its models. After that it shows
/// the ones that are in, and boxes for the others.
pub(super) const PATIENCE: u32 = world::HZ as u32 * 2;
/// Ticks between two looks at the cells that may turn live next.
const LOOK: u32 = world::HZ as u32 / 2;

/// Where a cell-owned root rests, in the frame of its own cell.
pub(super) struct Home {
    cell: Cell,
    rest: Mat4,
    /// Stands past the live cells. It gives no light to its surroundings and
    /// draws the coarsest mesh of a clustered model.
    pub far: bool,
}
/// A static tree of a cell that is not live, near enough to need its models:
/// the cell's content, and the first entity of the tree with its end.
pub(crate) type Beyond = (Arc<Content>, (usize, usize));

/// One mesh of a static tree at rest, for the pictures drawn of it from afar.
pub(crate) struct ViewPiece {
    pub slot: usize,
    /// Within the model's own geometry. See `Visuals::indices_of`.
    pub indices: Range<u32>,
    /// From the mesh to the root of the tree.
    pub place: Mat4,
    pub min: Vec3,
    pub max: Vec3,
    /// What of it stands in the way of light, from `Piece::solids`.
    pub solid: Vec<([Vec3; 2], Option<Mat4>)>,
    /// Linear.
    pub color: Vec3,
    pub texture: Option<u32>,
    /// First level of the texture that has loaded.
    pub first: f32,
    pub cutoff: f32,
    pub roughness: f32,
    pub repeat: f32,
    /// As the packed instance of a live model holds it.
    pub wind: Option<art::visual::wind::Wind>,
    /// It casts a shadow, or something unseen that stands for the model does.
    pub casts: bool,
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
    /// The cluster rows that copies in live cells borrow, see `visual_rows`.
    pub rows: Ledger,
    /// Some copies still wait for rows, or the live set changed.
    pub unsettled: bool,
    tags: VecDeque<u32>,
    next: u32,
    /// Entities the planner draws. One that also holds a prop keeps the
    /// prop's kind and asset, which stay with the cell renderer.
    drawn: HashMap<String, Option<(String, Option<String>)>>,
    /// First entities of the trees that stand past the live cells.
    beyond: HashSet<(Cell, usize)>,
    omitted: usize,
    /// Live cells by the tick at which they turned live, with the one at which
    /// their models came to stand. `None` while they wait for their pages.
    stands: HashMap<Cell, (u32, Option<u32>)>,
    /// When the first waiting cell runs out of patience.
    due: Option<u32>,
    /// Pages of the models that a cell places, for the cells near the focus.
    needs: HashMap<Cell, (Arc<Content>, Arc<[u32]>)>,
    looked: Option<u32>,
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
    far: bool,
}
impl Want {
    fn entity(&self) -> &world::Entity {
        &self.content.entities[self.index]
    }
}

impl Cells {
    /// Count the room that `catalog` sets aside. `jobs` are the cluster rows of
    /// the scene itself, `breaks` its models that only show once they broke.
    pub(super) fn new(catalog: &Catalog, shared: usize, first_tag: u32, jobs: &Jobs, breaks: &BTreeSet<usize>) -> Result<Self, String> {
        let copies = catalog.copies()?;
        let slot = |i: usize| catalog.hierarchy[i].slot as usize;
        let reserved = (0..catalog.hierarchy.len()).filter(|&i| copies[slot(i)][1] > 0 || breaks.contains(&slot(i))).collect();
        Ok(Self {
            shared,
            rows: Ledger::new(&catalog.hierarchy, reserved, jobs),
            next: first_tag,
            free: copies.iter().map(|c| c[1].min(u64::from(u32::MAX)) as u32).collect(),
            ..Default::default()
        })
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
    /// The tick from which on the models of a live cell stand in for its
    /// distant form, or `None` while it waits for them.
    pub(super) fn since(&self, cell: Cell, since: u32) -> Option<u32> {
        self.stands.get(&cell).filter(|s| s.0 == since).map_or(Some(since), |s| s.1)
    }
    /// Pages of the models that a cell's content places.
    fn needs(&mut self, catalog: &Catalog, content: &Arc<Content>) -> Arc<[u32]> {
        fn walk(catalog: &Catalog, v: &Visual, root: bool, out: &mut BTreeSet<u32>) {
            if !root && !v.visible {
                return;
            }
            if v.kind != "group" {
                out.extend(catalog.cells.get(&v.geometry_key()).and_then(|c| catalog.models[c.slot as usize].page));
            }
            v.parts.iter().for_each(|p| walk(catalog, p, false, out));
        }
        if let Some((_, pages)) = self.needs.get(&content.cell).filter(|n| Arc::ptr_eq(&n.0, content)) {
            return pages.clone();
        }
        let mut out = BTreeSet::new();
        for v in content.entities.iter().filter_map(|e| e.components.visual.as_ref()) {
            walk(catalog, v, true, &mut out);
        }
        let pages: Arc<[u32]> = out.into_iter().collect();
        self.needs.insert(content.cell, (content.clone(), pages.clone()));
        pages
    }
    /// Whether the planner draws the tree that starts with this entity of a
    /// cell which is not live.
    pub(super) fn beyond(&self, cell: Cell, tree: usize) -> bool {
        self.beyond.contains(&(cell, tree))
    }
    fn claim(&mut self, catalog: &Catalog, root: &mut Root) -> bool {
        let mut need = BTreeMap::<usize, u32>::new();
        let mut pieces = 0;
        let far = root.home.as_ref().is_some_and(|h| h.far);
        for part in &root.parts {
            // Reserved are poses, which none past the live cells takes. Their
            // only limit is the instance buffer.
            if !far {
                *need.entry(part.slot).or_default() += 1;
            }
            pieces += catalog.models[part.slot].pieces.len();
        }
        if pieces > self.pieces || need.iter().any(|(&slot, &n)| self.free[slot] < n) {
            return false;
        }
        self.pieces -= pieces;
        for (slot, n) in need {
            self.free[slot] -= n;
        }
        root.tag = self.tags.pop_front().unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        });
        true
    }
    pub(super) fn release(&mut self, catalog: &Catalog, root: Root) {
        self.tags.push_back(root.tag);
        let far = root.home.as_ref().is_some_and(|h| h.far);
        for part in root.parts {
            self.free[part.slot] += u32::from(!far);
            self.pieces += catalog.models[part.slot].pieces.len();
            self.give_back(part.cluster_jobs);
        }
    }
    /// Hand a standing root from the live cells to the ones past them, or back.
    /// `None` when the live cells have no room for it.
    fn turn(&mut self, catalog: &Catalog, mut root: Root, far: bool) -> Option<Root> {
        let tag = root.tag;
        let bare = root.parts.iter_mut().map(|p| std::mem::take(&mut p.cluster_jobs)).collect::<Vec<_>>();
        for (part, jobs) in root.parts.iter().zip(bare) {
            self.pieces += catalog.models[part.slot].pieces.len();
            self.free[part.slot] += u32::from(far);
            self.give_back(jobs);
        }
        self.tags.push_front(tag);
        root.home.as_mut()?.far = far;
        self.claim(catalog, &mut root).then_some(root)
    }
    fn give_back(&mut self, rows: Vec<Option<usize>>) {
        rows.into_iter().flatten().for_each(|row| self.rows.release(row));
    }
    pub(super) fn report(&self, roots: usize) -> Value {
        json!({"placements":roots-self.shared,"beyond":self.beyond.len(),"standIns":self.omitted,
            "waiting":self.stands.values().filter(|s|s.1.is_none()).count(),"free":self.free.iter().map(|&n|u64::from(n)).sum::<u64>()})
    }
}

impl Planner {
    /// Match the cell-owned roots to the live set. A root keeps its motion and
    /// detail history for as long as its entity stays, and across a change of
    /// the frame origin. `beyond` lists static trees to place past the live
    /// cells, the most wanted first. `whole` is a film or a still, where cells
    /// hand over as if their models had always been there. Returns whether
    /// anything changed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_cells(&mut self, project: &Project, manifest: &Manifest, region: &Region, live: &Live, beyond: &[Beyond], pictures: &[u32], tick: u32, whole: bool) -> Result<bool, String> {
        let catalog = &manifest.visuals;
        if catalog.cells.is_empty() {
            return Ok(false);
        }
        self.look_ahead(catalog, region, live, pictures, tick, whole)?;
        let leaving: Vec<Cell> = leaving(live, tick).map(|v| v.0).collect::<BTreeSet<_>>().into_iter().collect();
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&region.key, &leaving, self.pages.changes, self.cells.due.is_some_and(|t| tick >= t)).hash(&mut h);
            beyond.iter().for_each(|(c, t)| (c.cell, t.0).hash(&mut h));
            h.finish()
        };
        if self.cells.key == Some(key) {
            return Ok(false);
        }
        let w = &region.world;
        self.await_models(catalog, region, live, beyond, &leaving, tick, whole)?;
        let mut wants: Vec<Want> = vec![];
        let mut seen = HashSet::<String>::new();
        let mut add = |content: &Arc<Content>, tree: (usize, usize), far: bool| {
            for index in tree.0..tree.1 {
                let e = &content.entities[index];
                if e.components.visual.is_some() && seen.insert(e.id.clone()) {
                    wants.push(Want { content: content.clone(), tree, index, far });
                }
            }
        };
        for cell in live.cells() {
            let content = w.content(cell)?;
            for &tree in &content.trees {
                if live.absent.binary_search(&content.entities[tree.0].id).is_err() {
                    add(&content, tree, false)
                }
            }
        }
        for id in &live.visitors {
            let Some(cell) = w.home(id) else { continue };
            let content = w.content(cell)?;
            if let Some(&tree) = content.trees.iter().find(|t| content.entities[t.0].id == *id) {
                add(&content, tree, false)
            }
        }
        for &cell in leaving.iter().filter(|&&c| w.cached(c)) {
            let content = w.content(cell)?;
            for &tree in &content.trees {
                let root = &content.entities[tree.0];
                if !movable(root, |_| None) {
                    add(&content, tree, false)
                }
            }
        }
        for (content, tree) in beyond {
            add(content, *tree, true)
        }
        let size = f64::from(w.size());
        let offset = |c: Cell, from: Cell| {
            Vec3::from_array(std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(from[i])) as f64 * size) as f32))
        };
        let shift = Mat4::from_translation(offset(self.cells.origin, live.origin));
        let moved = self.cells.key.is_some() && self.cells.origin != live.origin;
        self.names.forget();
        let mut old: HashMap<String, Root> = self.roots.drain(self.cells.shared..).map(|r| (r.id.clone(), r)).collect();
        let gone: Vec<String> = old.keys().filter(|id| !seen.contains(*id)).cloned().collect();
        for id in gone {
            if let Some(root) = old.remove(&id) {
                self.cells.release(catalog, root)
            }
        }
        self.cells.drawn.clear();
        self.cells.beyond.clear();
        self.cells.omitted = 0;
        for want in &wants {
            let e = want.entity();
            let mut kept = old.remove(&e.id);
            if let Some(root) = kept.take_if(|r| r.home.as_ref().is_some_and(|h| h.far != want.far)) {
                kept = self.cells.turn(catalog, root, want.far);
            }
            let waits = !want.far && self.cells.stands.get(&want.content.cell).is_some_and(|s| s.1.is_none());
            let root = match kept {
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
                None if waits => continue,
                None => match self.cell_root(project, manifest, want) {
                    Ok(root) if root.parts.iter().any(|p| self.models[p.slot].base.is_none()) => None,
                    Ok(mut root) => self.cells.claim(catalog, &mut root).then_some(root),
                    Err(_) => None,
                },
            };
            let Some(mut root) = root else {
                self.cells.omitted += usize::from(!want.far);
                continue;
            };
            if let Some(home) = &root.home {
                root.fallback = Mat4::from_translation(offset(home.cell, live.origin)) * home.rest;
            }
            let prop = e.components.prop.as_ref().map(|p| (p.kind.clone(), p.asset.clone()));
            self.cells.drawn.insert(root.id.clone(), prop);
            self.roots.push(root);
        }
        for (content, tree) in beyond {
            let mut seen = content.entities[tree.0..tree.1].iter().filter(|e| e.components.visual.is_some());
            if seen.all(|e| self.cells.drawn.contains_key(&e.id)) {
                self.cells.beyond.insert((content.cell, tree.0));
            }
        }
        self.ready.find(&mut self.roots, catalog);
        self.cells.key = Some(key);
        self.cells.unsettled = true;
        self.cells.origin = live.origin;
        Ok(true)
    }

    /// Find what the live cells, the ones they replace and the trees past them
    /// draw, and which live cells still wait for a page.
    #[allow(clippy::too_many_arguments)]
    fn await_models(&mut self, catalog: &Catalog, region: &Region, live: &Live, beyond: &[Beyond], leaving: &[Cell], tick: u32, whole: bool) -> Result<(), String> {
        if self.pages.is_empty() {
            return Ok(());
        }
        let w = &region.world;
        self.pages.now.clear();
        self.cells.due = None;
        let mut stands = HashMap::new();
        for r in &live.cells {
            let needs = self.cells.needs(catalog, &w.content(r.cell)?);
            self.pages.now.extend(needs.iter());
            let old = self.cells.stands.get(&r.cell).filter(|s| s.0 == r.since);
            let ready = needs.iter().all(|&p| self.pages.loaded(p));
            let since = match old {
                Some((_, Some(at))) => Some(*at),
                // The first look at a cell whose models are all in.
                None if ready => Some(r.since),
                _ if ready && whole => Some(r.since),
                _ if ready || tick >= r.since + PATIENCE && !whole => Some(tick),
                _ => {
                    let due = r.since + PATIENCE;
                    self.cells.due = Some(self.cells.due.map_or(due, |t| t.min(due)));
                    None
                }
            };
            stands.insert(r.cell, (r.since, since));
        }
        self.cells.stands = stands;
        let homes = live.visitors.iter().filter_map(|id| w.home(id));
        let others = homes.chain(leaving.iter().copied().filter(|&c| w.cached(c))).collect::<BTreeSet<_>>();
        for cell in others {
            let needs = self.cells.needs(catalog, &w.content(cell)?);
            self.pages.now.extend(needs.iter());
        }
        for (content, _) in beyond {
            let needs = self.cells.needs(catalog, content);
            self.pages.now.extend(needs.iter());
        }
        Ok(())
    }
    /// Pages that the live cells need and that are not in.
    pub(super) fn lacking(&mut self, catalog: &Catalog, region: &Region, live: &Live) -> Result<Vec<u32>, String> {
        let mut out = BTreeSet::new();
        if !self.pages.is_empty() {
            for r in &live.cells {
                out.extend(self.cells.needs(catalog, &region.world.content(r.cell)?).iter());
            }
        }
        out.retain(|&page| !self.pages.loaded(page));
        Ok(out.into_iter().collect())
    }
    /// What may be drawn next: pictures of distant models, then the cells
    /// around the live ones whose content is already here.
    fn look_ahead(&mut self, catalog: &Catalog, region: &Region, live: &Live, pictures: &[u32], tick: u32, whole: bool) -> Result<(), String> {
        if self.pages.is_empty() {
            return Ok(());
        }
        let look = tick / LOOK;
        if self.cells.looked == Some(look) && !whole && self.pages.aside.starts_with(pictures) {
            return Ok(());
        }
        self.cells.looked = Some(look);
        let mut aside = pictures.to_vec();
        let mut seen = pictures.iter().copied().collect::<BTreeSet<_>>();
        let mut next = BTreeSet::new();
        if !whole {
            for r in &live.cells {
                let around = (0..27).map(|k| [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1]);
                next.extend(around.map(|d| std::array::from_fn(|i| r.cell[i].saturating_add(d[i]))).filter(|&c: &Cell| !live.contains(c)));
            }
        }
        let w = &region.world;
        for &cell in next.iter().filter(|&&c| w.cached(c)) {
            for &page in self.cells.needs(catalog, &w.content(cell)?).iter() {
                if seen.insert(page) {
                    aside.push(page);
                }
            }
        }
        self.pages.aside = aside;
        // Forget cells that are neither live nor next to one.
        self.cells.needs.retain(|c, _| live.contains(*c) || next.contains(c));
        Ok(())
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
            pose_hint: usize::MAX,
            relative: anchor.relative,
            fallback: anchor.fallback,
            visible: anchor.visible,
            home: Some(Home { cell: content.cell, rest: anchor.fallback, far: want.far }),
            parts: vec![],
            look: None,
            dress: None,
            beat: Default::default(),
            hidden: false,
            gone: false,
            rigged: false,
            breaks: false,
            broken: false,
            last_parent: anchor.fallback,
            hand: None,
            placed: false,
        };
        let rtt: BTreeMap<&str, u32> = self.rtt_slots.iter().map(|(k, &v)| (k.as_str(), v)).collect();
        let mut slots = |v: &Visual| manifest.visuals.cells.get(&v.geometry_key()).map(|c| c.slot);
        root.attach(visual, project, manifest, &rtt, &mut slots, Mat4::IDENTITY, 1., true, false, true, 0., true, false, false, true, None, "Visual")?;
        Ok(root)
    }

    /// What a static tree of a cell looks like at rest, in the frame of its
    /// root. `None` when a picture cannot show it: a mesh is missing, bends
    /// with a skeleton, or nothing of it is solid.
    pub(super) fn view_pieces(&self, project: &Project, manifest: &Manifest, (content, tree): &Beyond) -> Option<Vec<ViewPiece>> {
        let mut out = vec![];
        let mut base = None;
        for index in tree.0..tree.1 {
            let want = Want { content: content.clone(), tree: *tree, index, far: true };
            let e = want.entity();
            if index == tree.0 {
                let y = content.ground.height(e.components.transform.translation[0], e.components.transform.translation[2]);
                let t = &e.components.transform;
                let place = Mat4::from_scale_rotation_translation(
                    Vec3::from_array(t.scale),
                    Quat::from_array(t.rotation).normalize(),
                    Vec3::from_array(t.translation) + Vec3::Y * y,
                );
                base = Some(place.inverse()).filter(Mat4::is_finite);
            }
            if e.components.visual.is_none() {
                continue;
            }
            let root = self.cell_root(project, manifest, &want).ok()?;
            if !root.visible {
                continue;
            }
            let stands_for = root.parts.iter().any(|p| p.shadow_only);
            for part in root.parts.iter().filter(|p| !p.shadow_only) {
                let model = &manifest.visuals.models[part.slot];
                if model.morph_rows() > 0 {
                    return None;
                }
                let mut pose = Pose::default();
                if !model.rig.is_empty() {
                    model.rig.sample(&self.keys, part.clip, 0., part.looping, &mut pose);
                }
                let place = base? * root.fallback * part.local;
                for (i, piece) in model.pieces.iter().enumerate() {
                    if i < 32 && part.section_mask & (1 << i) == 0 || piece.tress == Some(Tress::Strands) {
                        continue;
                    }
                    if piece.skin.is_some() {
                        return None;
                    }
                    let place = piece.node.map_or(place, |n| place * pose.world[n]);
                    if let Some(piece) = solid(part, i, piece, place) {
                        out.push(ViewPiece { casts: piece.casts || stands_for, ..piece });
                    }
                }
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

/// The plain surface of one piece, resolved as `extract` does. Glass and
/// other blended pieces are left out.
fn solid(part: &Part, i: usize, piece: &Piece, place: Mat4) -> Option<ViewPiece> {
    let mut m = if part.imported { piece.coarse_material().clone() } else { part.finish.clone() };
    if let Some(layer) = part.override_layer {
        m.texture = Some(layer);
        m.average = part.finish.average;
        m.roughness = 1.;
        m.cutoff = part.finish.cutoff;
    }
    let tint = Vec3::from_slice(&part.finish.color[..3]);
    let mut color = if part.imported { Vec3::from_slice(&m.color[..3]) } else { Vec3::ONE };
    let mut opacity = part.finish.color[3];
    let mut repeat = part.finish.repeat * if part.imported { m.repeat } else { 1. };
    if let Some(pm) = part.piece_materials.get(i).and_then(Option::as_ref) {
        if let Some((slot, average, cutoff)) = pm.surface_layer {
            m.texture = Some(slot);
            m.average = average;
            m.roughness = 1.;
            if cutoff > 0. {
                m.cutoff = cutoff;
            }
        } else if pm.from_slot_map && part.override_layer.is_some() {
            m.texture = None;
            m.cutoff = 0.;
        }
        color = pm.color.map_or(color, Vec3::from_array);
        if part.imported || !part.explicit_roughness {
            m.roughness = pm.roughness.unwrap_or(m.roughness);
        }
        if !part.explicit_repeat {
            repeat = pm.repeat.unwrap_or(repeat);
        }
        opacity *= pm.opacity.unwrap_or(1.);
        match pm.blend {
            Some(world::materials::BlendMode::Opaque) => m.blend = false,
            Some(world::materials::BlendMode::Masked) => (m.blend, m.cutoff) = (false, pm.cutoff.max(0.001)),
            Some(world::materials::BlendMode::Translucent) => m.blend = true,
            None => {}
        }
    }
    let shading = part.finish.shading.or(m.shading).unwrap_or_default();
    if m.blend || opacity < 0.5 || shading.transmission() > 0.5 {
        return None;
    }
    if part.imported && m.cutoff > 0. {
        m.cutoff /= m.color[3].max(1e-8);
    }
    Some(ViewPiece {
        slot: part.slot,
        indices: piece.first..piece.first + piece.count,
        place,
        min: Vec3::from_array(piece.min),
        max: Vec3::from_array(piece.max),
        // Light falls through leaves.
        solid: if !part.casts || m.cutoff > 0. {
            vec![]
        } else if piece.boxes.is_empty() {
            vec![([piece.min.into(), piece.max.into()], None)]
        } else {
            piece.solids().map(|s| (s.bounds, s.slant)).collect()
        },
        color: tint * color,
        texture: m.texture,
        first: 0.,
        cutoff: m.cutoff,
        roughness: m.roughness.clamp(0., 1.),
        repeat,
        wind: m.wind.and_then(|w| art::visual::wind::Wind::unpack(shading.packed() << 8 & 0x700 | w.pack())),
        casts: part.casts && shading.casts_shadow != Some(false),
    })
}
