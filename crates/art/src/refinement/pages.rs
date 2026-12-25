use super::builder::{self, Draft};
use super::*;
use crate::{
    Mesh,
    visual::{Imported, ModelVertex, Stream},
    work::{self, Shelf},
};
use world::visual::Form;
use world::{Project, Visual};

/// Triangles that a clustered piece may keep in memory for good, whatever it
/// looks like: some 64 KiB.
pub(super) const KEPT_TRIANGLES: usize = 4096;
/// The coarse target of a piece without a coarse version of its own.
const COARSE_TRIANGLES: usize = 2400;

struct Packed<V> {
    map: Places,
    vertices: Vec<V>,
    indices: Vec<u32>,
}
impl<V: Copy> Packed<V> {
    fn new() -> Self {
        Self {
            map: Places::default(),
            vertices: vec![],
            indices: vec![],
        }
    }
    fn bytes(&self) -> usize {
        self.vertices.len() * std::mem::size_of::<V>() + self.indices.len() * 4
    }
    fn append(&mut self, vertices: &[V], indices: &[u32]) -> [u32; 2] {
        let first = self.indices.len() as u32;
        for &old in indices {
            let i = *self.map.entry(old).or_insert_with(|| {
                let i = self.vertices.len() as u32;
                self.vertices.push(vertices[old as usize]);
                i
            });
            self.indices.push(i);
        }
        [first, indices.len() as u32]
    }
    fn set(&mut self, vertices: &[V], indices: &[u32], node: &mut Node, page: u32, base: u32) {
        let [first, count] = self.append(vertices, indices);
        node.geometry = [page, base + first, count];
    }
    fn preserve(&mut self, vertices:&[V], indices:&[Vec<u32>], group:&mut Group, base:u32, budget:&mut Support, contour:bool)
    where V:Point {
        if let Some(spans)=budget.forest(vertices,indices,group,&self.map,contour){
            group.support=spans.iter().map(|ids|{
                if ids.is_empty(){return [0,0]}
                let [at,n]=self.append(vertices,ids);
                [base+at,n]
            }).collect();
        }
    }
}
impl Packed<ModelVertex> {
    fn stream(self) -> Stream {
        Stream {
            vertices: self.vertices,
            indices: self.indices,
            ..Default::default()
        }
    }
}
impl Packed<crate::Vertex> {
    fn mesh(self) -> Mesh {
        let mut m = Mesh::default();
        m.verts = self.vertices;
        m.indices = self.indices;
        m
    }
}

#[derive(Default, Clone, Copy)]
struct Use {
    placements: usize,
    /// A placement whose transform the simulation drives. Presentation
    /// only: the hierarchy follows the interpolated matrix like any rigid
    /// draw and never reaches collision or replay.
    moving: bool,
    /// A clip poses the model's joints, or moves its nodes rigidly.
    clip: bool,
    blend: bool,
    /// A material program moves its vertices, past the bounds of any node.
    displaced: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Budget {
    placed_nodes: usize,
    indirect: usize,
    /// The shared output must hold every placed floor and the largest cut.
    floors: usize,
    largest: usize,
    vertices: usize,
    indices: usize,
    max_page_vertices: usize,
    max_page_indices: usize,
    support: Support,
    limits: Limits,
}
impl Default for Budget {
    fn default() -> Self {
        Self::with_limits(Limits::PORTABLE)
    }
}
impl Budget {
    pub(crate) fn with_limits(limits: Limits) -> Self {
        Self {
            placed_nodes: 0,
            indirect: 0,
            floors: 0,
            largest: 0,
            vertices: 0,
            indices: 0,
            max_page_vertices: 0,
            max_page_indices: 0,
            support: Support::default(),
            limits,
        }
    }
    pub(crate) fn for_project(project: &Project) -> Self {
        Self::with_limits(Limits::for_project(project))
    }
    /// Optional late additions for alpha cards may borrow only unused
    /// hierarchy support, after all opaque prototypes have been packed.
    pub(crate) fn spare(&self) -> usize {
        self.support.spare()
    }
    fn reserve(&mut self, g: &Group, count: usize) -> bool {
        self.placed_nodes += g.places() * count;
        self.indirect += count;
        self.floors += g.floor().min(g.capacity()) * count;
        self.largest = self.largest.max(g.capacity());
        self.placed_nodes <= self.limits.placed_nodes
            && self.indirect <= self.limits.placed_groups
            && self.floors + self.largest <= self.limits.cut_indices
    }
}
pub(crate) struct Models {
    uses: BTreeMap<String, Use>,
    clustered_candidates: BTreeSet<String>,
    /// Forests built ahead by `draft_all`, one entry per piece.
    drafts: BTreeMap<String, Vec<Option<Draft>>>,
    budget: Budget,
    max_vertices: usize,
    max_indices: usize,
    dense_triangles: usize,
}
impl Models {
    fn source_triangles(data: &Imported) -> usize {
        if let Some(detail) = &data.model.detail {
            detail.ranges.iter().map(|r| r[1] as usize).sum::<usize>() / 3
        } else {
            data.stream.indices.len() / 3
        }
    }
    fn model_transparent(model: &crate::visual::Model) -> bool {
        model.pieces.iter().any(|p| {
            p.material.blend
                || p.material.color[3] < 0.9999 && p.material.cutoff == 0.
                || p.material.shading.is_some_and(|s| s.transmission() > 0.)
        })
    }
    fn model_deformed(model: &crate::visual::Model) -> bool {
        !model.rig.morphs.is_empty() || model.pieces.iter().any(|p| p.morph.is_some())
    }
    pub fn new(p: &Project, models: &BTreeMap<String, Imported>, shelf: &dyn Shelf) -> Self {
        fn visit(p: &Project, v: &Visual, moving: bool, opaque: bool, form: Option<Form>, out: &mut BTreeMap<String, Use>) {
            let opaque = opaque && v.opacity >= 0.9999;
            let form = v.form.or(form);
            if let Some(name) = &v.asset {
                let u = out.entry(name.clone()).or_default();
                // Most breaking things stand whole. Those that do not borrow their place at run time.
                if form != Some(Form::Broken) || u.placements == 0 {
                    u.placements += 1;
                }
                u.moving |= moving;
                u.clip |= v.clip.is_some();
                u.blend |= !opaque || v.shading.is_some_and(|s|s.transmission()>0.);
                for m in v.material.iter().chain(v.materials.values()).filter_map(|id| world::materials::resolve(p, id)) {
                    u.blend |= m.blend == world::materials::BlendMode::Translucent;
                    u.displaced |= m.has_vertex();
                }
            }
            for child in &v.parts {
                visit(p, child, moving, opaque, form, out)
            }
        }
        let mut uses = BTreeMap::new();
        for e in &p.scene.entities {
            let Some(v) = &e.components.visual else {
                continue;
            };
            let mut moving = false;
            let mut visited = BTreeSet::new();
            let mut entity = Some(e);
            while let Some(e) = entity {
                if !visited.insert(e.id.as_str()) {
                    break;
                }
                let c = &e.components;
                moving |= c.driver.is_some()
                    || c.body
                        .as_ref()
                        .is_some_and(|b| b.kind != world::physics::BodyKind::Static);
                entity = e.parent.as_deref().and_then(|s| p.by_id(s));
            }
            visit(p, v, moving, true, None, &mut uses);
        }
        let geom = p.budgets().geometry;
        let max_vertices = geom.vertices.min(u32::MAX as usize);
        let max_indices = geom.indices.min(u32::MAX as usize);
        let mut budget = Budget::for_project(p);
        let mut clustered_candidates = BTreeSet::new();
        let mut dense_triangles = 0usize;
        for (key, u) in &uses {
            let Some(model) = models.get(key) else {
                continue;
            };
            let settings = p
                .assets
                .get(key)
                .map_or(&serde_json::Value::Null, |a| &a.settings);
            let eligible = !u.blend
                && !u.displaced
                && !Self::model_transparent(&model.model)
                && !Self::model_deformed(&model.model);
            let may_cluster = eligible
                && settings.get("clustered").is_some()
                && Settings::resolve(settings).ok().flatten().is_some();
            if may_cluster {
                clustered_candidates.insert(key.clone());
            } else {
                budget.vertices += model.stream.vertices.len() + model.detail.vertices.len();
                budget.indices += model.stream.indices.len() + model.detail.indices.len();
            }
            if eligible {
                let tris = Self::source_triangles(model);
                if tris >= ADVICE_MODEL_TRIANGLES {
                    dense_triangles = dense_triangles.saturating_add(tris.saturating_mul(u.placements));
                }
            }
        }
        let mut out = Self {
            uses,
            clustered_candidates,
            drafts: BTreeMap::new(),
            budget,
            max_vertices,
            max_indices,
            dense_triangles,
        };
        out.draft_all(p, models, shelf);
        out
    }

    /// The geometry that forests start from.
    fn source(data: &Imported) -> &Stream {
        if data.model.detail.is_some() { &data.detail } else { &data.stream }
    }
    /// The coarse target, the first index and their number, and the settings
    /// of one piece's forest.
    fn piece_recipe(data: &Imported, i: usize, settings: Settings) -> (usize, [u32; 2], Settings) {
        let (piece, detail) = (&data.model.pieces[i], &data.model.detail);
        let range = detail.as_ref().map_or([piece.first, piece.count], |d| d.ranges[i]);
        // Without a coarse version of its own a model gets as much as an import
        // gives by default, however many triangles it has.
        let coarse = if detail.is_some() { piece.count / 3 } else { (range[1] / 30).min(COARSE_TRIANGLES as u32) };
        (coarse as usize, range, Settings { skinned: piece.skin.is_some(), cutout: piece.material.cutoff > 0., ..settings })
    }
    /// The triangles that one piece's forest starts from.
    fn piece_source(data: &Imported, i: usize) -> (&[ModelVertex], &[u32]) {
        let (source, (_, [first, count], _)) = (Self::source(data), Self::piece_recipe(data, i, Settings::default()));
        (&source.vertices, &source.indices[first as usize..(first + count) as usize])
    }
    /// How many of the finest levels come as pages, together with the roots.
    /// None when the group is small enough to stay in memory as a whole.
    ///
    /// What stays also stands in for the model where nothing streams: in
    /// reflections, for a camera on an arm and in distant views. A rigid model
    /// therefore keeps a level that is true to a hundredth of its size.
    fn streamed(draft: &Draft, piece: &crate::visual::Piece, settings: Settings) -> Option<usize> {
        if draft.apex.is_empty() || settings.near_support_kib > 0 || settings.contour_support {
            return None;
        }
        let mut room = KEPT_TRIANGLES * 3;
        let mut first = draft.apex.len() - 1;
        room = room.saturating_sub(draft.apex[first].0.len());
        while first > 0 && draft.apex[first - 1].0.len() <= room {
            first -= 1;
            room -= draft.apex[first].0.len();
        }
        let roots = draft.indices[..draft.group.roots as usize].iter().map(Vec::len).sum::<usize>();
        if first == 0 && roots <= room {
            return None;
        }
        if piece.skin.is_none() {
            let size = (Vec3::from(piece.max) - Vec3::from(piece.min)).length();
            first = first.min(draft.apex.iter().rposition(|l| l.1 <= size * 0.01).unwrap_or(0));
        }
        Some(first)
    }
    fn draft(data: &Imported, i: usize, settings: Settings, threads: usize) -> Option<Draft> {
        let (vertices, input) = Self::piece_source(data, i);
        let (coarse, _, settings) = Self::piece_recipe(data, i, settings);
        builder::build_on(threads, vertices, input, coarse, settings, 0, i as u32)
    }
    /// Building a forest takes nearly all the time of a cook and depends on
    /// its own piece alone, so a model that did not change gets its forests
    /// from the shelf. Pages and budgets depend on the order, so `cook` still
    /// assigns them one model after another.
    fn draft_all(&mut self, p: &world::Project, models: &BTreeMap<String, Imported>, shelf: &dyn Shelf) {
        let mut wanted = vec![];
        for name in &self.clustered_candidates {
            let (Some(data), Some(asset)) = (models.get(name), p.assets.get(name)) else { continue };
            let Ok(Some(settings)) = Settings::resolve(&asset.settings) else { continue };
            if is_auto(&asset.settings)
                && (Self::source_triangles(data) < ADVICE_MODEL_TRIANGLES || self.dense_triangles < ADVICE_SCENE_TRIANGLES)
            {
                continue;
            }
            wanted.push((name, data, settings));
        }
        let found = work::spread(&wanted, |(_, data, _)| Self::source_triangles(data), |&(_, data, settings)| {
            let key = drafts::key(data, (0..data.model.pieces.len()).map(|i| Self::piece_recipe(data, i, settings)));
            let ready = shelf.find(&key).and_then(|b| drafts::read(&b, data.model.pieces.len(), Self::source(data).vertices.len()));
            (key, ready)
        });
        let (mut jobs, mut missing) = (vec![], BTreeMap::new());
        for (&(name, data, settings), (key, ready)) in wanted.iter().zip(found) {
            if ready.is_none() {
                jobs.extend((0..data.model.pieces.len()).map(|i| (name, data, i, settings)));
                missing.insert(name, key);
            }
            self.drafts.insert(name.clone(), ready.unwrap_or_default());
        }
        // One changed model alone would leave all other threads idle.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) / jobs.len().max(1);
        let built = work::spread(&jobs, |&(_, data, i, _)| Self::piece_source(data, i).1.len(), |&(_, data, i, settings)| Self::draft(data, i, settings, threads.max(1)));
        for (&(name, ..), draft) in jobs.iter().zip(built) {
            self.drafts.get_mut(name).unwrap().push(draft);
        }
        let drafts = &self.drafts;
        work::each(missing.into_iter().collect::<Vec<_>>().into_iter(), |(name, key)| shelf.keep(&key, &drafts::write(&drafts[name])));
    }

    /// The placement verdict alone, before any mesh is examined.
    #[cfg(test)]
    pub(crate) fn cook_reason(&self, name: &str) -> Option<&'static str> {
        let u = self.uses.get(name)?;
        Some(if u.blend { "transparent" } else { "clustered" })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn cook(
        &mut self,
        name: &str,
        settings: &serde_json::Value,
        slot: u32,
        base_first: u32,
        page_start: u32,
        data: &mut Imported,
        groups: &mut Vec<Group>,
        pages: &mut BTreeMap<u32, Stream>,
    ) -> Result<&'static str, String> {
        let was_candidate = self.clustered_candidates.remove(name);
        let drafts = self.drafts.remove(name);
        let reason = self.cook_inner(
            name,
            settings,
            slot,
            base_first,
            page_start,
            data,
            groups,
            pages,
            was_candidate,
            drafts,
        )?;
        if reason != "clustered" && was_candidate {
            self.budget.vertices += data.stream.vertices.len() + data.detail.vertices.len();
            self.budget.indices += data.stream.indices.len() + data.detail.indices.len();
        }
        Ok(reason)
    }

    /// Whether a model asks for clusters and may have them, as far as that can
    /// be told before its mesh is divided. Otherwise the reason why not.
    pub(crate) fn wanted(
        &self,
        name: &str,
        settings: &serde_json::Value,
        data: &Imported,
    ) -> Result<Result<Settings, &'static str>, String> {
        // Clusters are a per-model choice, off unless the settings ask. The
        // cooker cannot see cameras or how large a model appears, so it
        // never decides on a model's behalf.
        if settings.get("clustered").is_none() {
            return Ok(Err("not requested"));
        }
        let Some(settings_value) = Settings::resolve(settings)? else {
            return Ok(Err("disabled"));
        };
        let Some(u) = self.uses.get(name) else {
            return Ok(Err("unplaced"));
        };
        let model = &data.model;
        if u.blend || Self::model_transparent(model) {
            return Ok(Err("transparent"));
        }
        if u.displaced {
            return Ok(Err("displaced"));
        }
        // Skinning keeps clusters: nodes carry per-joint bounds and the
        // simplifier keeps weights where the dominant joint changes. Blend
        // shapes move vertices no bound can follow, so they stay conventional.
        if Self::model_deformed(model) {
            return Ok(Err("deformed"));
        }
        if is_auto(settings)
            && (Self::source_triangles(data) < ADVICE_MODEL_TRIANGLES
                || self.dense_triangles < ADVICE_SCENE_TRIANGLES)
        {
            return Ok(Err("below cluster threshold"));
        }
        Ok(Ok(settings_value))
    }

    #[allow(clippy::too_many_arguments)]
    fn cook_inner(
        &mut self,
        name: &str,
        settings: &serde_json::Value,
        slot: u32,
        base_first: u32,
        page_start: u32,
        data: &mut Imported,
        groups: &mut Vec<Group>,
        pages: &mut BTreeMap<u32, Stream>,
        was_candidate: bool,
        mut drafts: Option<Vec<Option<Draft>>>,
    ) -> Result<&'static str, String> {
        let settings_value = match self.wanted(name, settings, data)? {
            Ok(settings) => settings,
            Err(reason) => return Ok(reason),
        };
        let model = &data.model;
        let source = Self::source(data);
        let mut foundation = Packed::new();
        let mut ranges = vec![];
        let mut staged = Vec::<Packed<ModelVertex>>::new();
        let mut levels = vec![];
        let mut built = vec![];
        let mut budget = self.budget;
        budget.support.start_asset(settings_value.near_support_kib * 1024);
        let vertices = &source.vertices;
        // The transfer target of a page is soft: one set that cannot be split
        // may be larger. What needs more than is left opens the next page.
        const ALONE: usize = usize::MAX / 2;
        let last_page = budget.limits.max_page_id as usize;
        let fits = |staged: &mut Vec<Packed<ModelVertex>>, need: usize| {
            if staged.last().is_none_or(|last| !last.indices.is_empty() && last.bytes() + need > settings_value.page_kib * 1024) {
                if page_start as usize + staged.len() >= last_page {
                    return false;
                }
                staged.push(Packed::new());
            }
            true
        };
        let weight = |ids: &[u32]| ids.len() * (4 + std::mem::size_of::<ModelVertex>());
        for (i, piece) in model.pieces.iter().enumerate() {
            let draft = match &mut drafts {
                Some(ready) => ready[i].take(),
                None => Self::draft(data, i, settings_value, 1),
            };
            let Some(mut draft) = draft else {
                ranges.push(foundation.append(vertices, Self::piece_source(data, i).1));
                continue;
            };
            draft.group.slot = slot;
            if !budget.reserve(&draft.group, self.uses[name].placements) {
                return Ok("placed buffer budget");
            }
            let start = foundation.indices.len() as u32;
            if let Some(slot) = piece.material.texture {
                draft.group.materials.push(slot)
            }
            let roots = 0..draft.group.roots as usize;
            // Each finer level has a page to itself, since it is drawn alone.
            let away = Self::streamed(&draft, piece, settings_value);
            for (k, ((ids, error), closed)) in std::mem::take(&mut draft.apex).into_iter().zip(std::mem::take(&mut draft.closed)).enumerate() {
                if away.is_some_and(|n| k < n) {
                    if !fits(&mut staged, ALONE) {
                        return Ok("page budget");
                    }
                    let [first, count] = staged.last_mut().unwrap().append(vertices, &ids);
                    draft.group.apex.push(Apex { page: page_start + staged.len() as u32 - 1, first, count, error, closed });
                } else {
                    levels.push((ids, error, closed));
                }
            }
            if away.is_some() {
                // The finest level that stays takes the roots' place.
                ranges.push([start, levels[0].0.len() as u32]);
                for j in roots {
                    if !fits(&mut staged, if j == 0 { ALONE } else { weight(&draft.indices[j]) }) {
                        return Ok("page budget");
                    }
                    let page = page_start + staged.len() as u32 - 1;
                    staged.last_mut().unwrap().set(vertices, &draft.indices[j], &mut draft.group.nodes[j], page, 0);
                }
            } else {
                for j in roots {
                    foundation.set(vertices, &draft.indices[j], &mut draft.group.nodes[j], 0, base_first);
                }
                ranges.push([start, foundation.indices.len() as u32 - start]);
                if piece.material.cutoff == 0. {
                    foundation.preserve(vertices, &draft.indices, &mut draft.group, base_first, &mut budget.support, settings_value.contour_support);
                }
            }
            // A cutout's apex levels kept its covered area against the roots.
            for (ids, error, closed) in levels.drain(..) {
                let [at, count] = foundation.append(vertices, &ids);
                draft.group.apex.push(Apex { page: 0, first: base_first + at, count, error, closed });
            }
            for n in 0..draft.group.nodes.len() {
                let children = draft.group.nodes[n].child_range();
                if children.is_empty() {
                    continue;
                }
                // A parent can never be only partly replaced.
                if !fits(&mut staged, children.clone().map(|i| weight(&draft.indices[i])).sum()) {
                    return Ok("page budget");
                }
                let page = page_start + staged.len() as u32 - 1;
                let block = staged.last_mut().unwrap();
                for j in children {
                    block.set(
                        vertices,
                        &draft.indices[j],
                        &mut draft.group.nodes[j],
                        page,
                        0,
                    )
                }
            }
            built.push(draft.group);
        }
        if built.is_empty() {
            return Ok("no reducible cluster");
        }
        if !was_candidate {
            budget.vertices = budget
                .vertices
                .saturating_sub(data.stream.vertices.len() + data.detail.vertices.len());
            budget.indices = budget
                .indices
                .saturating_sub(data.stream.indices.len() + data.detail.indices.len());
        }
        budget.vertices += foundation.vertices.len();
        budget.indices += foundation.indices.len();
        let largest_page_v = staged.iter().map(|p| p.vertices.len()).max().unwrap_or(0);
        let largest_page_i = staged.iter().map(|p| p.indices.len()).max().unwrap_or(0);
        budget.max_page_vertices = budget.max_page_vertices.max(largest_page_v);
        budget.max_page_indices = budget.max_page_indices.max(largest_page_i);
        if budget.vertices.saturating_add(budget.max_page_vertices) > self.max_vertices
            || budget.indices.saturating_add(budget.max_page_indices) > self.max_indices
        {
            return Ok("stream budget");
        }
        for (piece, [first, count]) in data.model.pieces.iter_mut().zip(ranges) {
            piece.first = first;
            piece.count = count
        }
        // Original source and prepared files stay intact. Only the shipping
        // catalog exchanges its whole-object detail pointer for a forest.
        data.model.detail = None;
        data.model.steps.clear();
        data.detail = Stream::default();
        data.stream.vertices = foundation.vertices;
        data.stream.indices = foundation.indices;
        for (i, page) in staged.into_iter().enumerate() {
            pages.insert(page_start + i as u32, page.stream());
        }
        self.budget = budget;
        groups.extend(built);
        Ok("clustered")
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prototype(
    settings: &serde_json::Value,
    high: &Mesh,
    low: &Mesh,
    slot: u32,
    page: u32,
    placements: usize,
    base: u32,
    page_first: u32,
    budget: &mut Budget,
    max_vertices: usize,
    max_indices: usize,
) -> Result<Result<(Mesh, Mesh, Group), &'static str>, String> {
    // Like a model, a prototype is clustered only when its settings ask.
    if settings.get("clustered").is_none() {
        return Ok(Err("not requested"));
    }
    let Some(options) = Settings::resolve(settings)? else {
        return Ok(Err("disabled"));
    };
    if placements == 0 {
        return Ok(Err("unplaced"));
    }
    if is_auto(settings) {
        let tris = high.indices.len() / 3;
        if tris < ADVICE_MODEL_TRIANGLES || tris.saturating_mul(placements) < ADVICE_SCENE_TRIANGLES {
            return Ok(Err("below cluster threshold"));
        }
    }
    let Some(Draft { mut group, indices, apex, .. }) = builder::build(
        &high.verts,
        &high.indices,
        low.indices.len() / 3,
        options,
        slot,
        0,
    ) else {
        return Ok(Err("no reducible cluster"));
    };
    group.materials = high
        .verts
        .iter()
        .map(|v| v.finish[2] as u32)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut next = *budget;
    next.support.start_asset(options.near_support_kib * 1024);
    if !next.reserve(&group, placements) {
        return Ok(Err("placed buffer budget"));
    }
    let mut root = Packed::new();
    let mut rest = Packed::new();
    for (i, node) in group.nodes.iter_mut().enumerate() {
        if i < group.roots as usize {
            root.set(&high.verts, &indices[i], node, 0, base)
        } else {
            rest.set(&high.verts, &indices[i], node, page, page_first)
        }
    }
    if !settings["parts"].as_array().is_some_and(|parts|parts.iter().any(|p|p["leaves"].as_bool()==Some(true))) {
        root.preserve(&high.verts,&indices,&mut group,base,&mut next.support,options.contour_support);
    }
    // Instanced prototypes keep their roots as the floor. Their foundation
    // suffix is the near-only support range of the scenery cluster.
    drop(apex);
    next.vertices += root.vertices.len() + rest.vertices.len();
    next.indices += root.indices.len() + rest.indices.len();
    if next.vertices > max_vertices || next.indices > max_indices {
        return Ok(Err("stream budget"));
    }
    *budget = next;
    Ok(Ok((root.mesh(), rest.mesh(), group)))
}
