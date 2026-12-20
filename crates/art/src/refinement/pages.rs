use super::builder::{self, Draft};
use super::*;
use crate::{
    Mesh,
    visual::{Imported, ModelVertex, Stream},
};
use world::{Project, Visual};

struct Packed<V> {
    map: BTreeMap<u32, u32>,
    vertices: Vec<V>,
    indices: Vec<u32>,
}
impl<V: Copy> Packed<V> {
    fn new() -> Self {
        Self {
            map: BTreeMap::new(),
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

/// The automatic verdict on a model of `triangles` source triangles in a
/// scene whose dense models hold `placed` across their placements: a
/// conventional reason, or nothing when clusters should pay for themselves.
pub(crate) fn automatic(triangles: usize, placed: usize) -> Option<&'static str> {
    if triangles < AUTO_MODEL_TRIANGLES {
        Some("small")
    } else if placed < AUTO_SCENE_TRIANGLES {
        Some("light scene")
    } else {
        None
    }
}

/// Triangles of the finest level a model was imported with: what the
/// conventional path draws near the camera.
fn source_triangles(model: &Imported) -> usize {
    if model.model.detail.is_some() { model.detail.indices.len() / 3 } else { model.stream.indices.len() / 3 }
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
    /// A bound deformation rewrites the vertices themselves.
    deformed: bool,
    blend: bool,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Budget {
    placed_nodes: usize,
    indirect: usize,
    /// The shared output must hold every placed floor and the largest cut.
    floors: usize,
    largest: usize,
    vertices: usize,
    indices: usize,
    support: Support,
}
impl Budget {
    /// Optional late additions for alpha cards may borrow only unused
    /// hierarchy support, after all opaque prototypes have been packed.
    pub(crate) fn spare(&self) -> usize {
        self.support.spare()
    }
    fn reserve(&mut self, g: &Group, count: usize) -> bool {
        self.placed_nodes += g.nodes.len() * count;
        self.indirect += count;
        self.floors += g.floor().min(g.capacity()) * count;
        self.largest = self.largest.max(g.capacity());
        self.placed_nodes <= MAX_PLACED_NODES
            && self.indirect <= MAX_PLACED_GROUPS
            && self.floors + self.largest <= MAX_CUT_INDICES
    }
}
pub(crate) struct Models {
    uses: BTreeMap<String, Use>,
    budget: Budget,
    /// Source triangles of every placement of the models the automatic
    /// policy would cluster on their own size.
    placed: usize,
    /// Each model slot's verdict, for the policy report.
    choices: BTreeMap<u32, String>,
}
impl Models {
    pub fn new(p: &Project, models: &BTreeMap<String, Imported>) -> Self {
        fn visit(p:&Project, v: &Visual, moving: bool, opaque: bool, out: &mut BTreeMap<String, Use>) {
            let opaque = opaque && v.opacity >= 0.9999;
            if let Some(name) = &v.asset {
                let u = out.entry(name.clone()).or_default();
                u.placements += 1;
                u.moving |= moving;
                u.clip |= v.clip.is_some();
                u.deformed |= v.deformation.as_ref().is_some_and(|b|b.resolve(p).ok().flatten().is_some());
                u.blend |= !opaque || v.shading.is_some_and(|s|s.transmission()>0.);
            }
            for child in &v.parts {
                visit(p, child, moving, opaque, out)
            }
        }
        let mut uses = BTreeMap::new();
        for e in &p.scene.entities {
            let Some(v) = &e.components.visual else {
                continue;
            };
            let mut moving = false;
            let mut entity = Some(e);
            for _ in 0..=32 {
                let Some(e) = entity else { break };
                let c = &e.components;
                moving |= c.driver.is_some()
                    || c.body
                        .as_ref()
                        .is_some_and(|b| b.kind != world::physics::BodyKind::Static);
                entity = e.parent.as_deref().and_then(|s| p.by_id(s));
            }
            visit(p, v, moving, true, &mut uses);
        }
        let mut budget = Budget::default();
        for model in uses.keys().filter_map(|key| models.get(key)) {
            budget.vertices += model.stream.vertices.len() + model.detail.vertices.len();
            budget.indices += model.stream.indices.len() + model.detail.indices.len();
        }
        // What the scene's clusterable models would put in front of the
        // conventional path if every copy drew its finest level.
        let placed = uses
            .iter()
            .filter(|(_, u)| !u.deformed && !u.blend)
            .filter_map(|(name, u)| {
                let settings = p.assets.get(name).map(|a| &a.settings);
                let explicit = settings.and_then(|s| s.get("clustered"));
                let triangles = source_triangles(models.get(name)?);
                let wanted = match explicit {
                    Some(serde_json::Value::Bool(false)) => false,
                    Some(_) => true,
                    None => triangles >= AUTO_MODEL_TRIANGLES,
                };
                wanted.then_some(triangles * u.placements)
            })
            .sum();
        Self { uses, budget, placed, choices: BTreeMap::new() }
    }

    /// What the automatic policy chose for every model slot and why.
    pub fn policy(&self) -> Policy {
        Policy {
            model_triangles: AUTO_MODEL_TRIANGLES,
            scene_triangles: AUTO_SCENE_TRIANGLES,
            placed_triangles: self.placed,
            choices: self.choices.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn placed(&self) -> usize {
        self.placed
    }
    /// The placement verdict alone, before any mesh is examined.
    #[cfg(test)]
    pub(crate) fn cook_reason(&self, name: &str) -> Option<&'static str> {
        let u = self.uses.get(name)?;
        Some(if u.deformed { "animated" } else if u.blend { "transparent" } else { "clustered" })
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
        let triangles = source_triangles(data);
        let reason = self.choose(name, settings, slot, base_first, page_start, data, groups, pages)?;
        let explicit = settings.get("clustered").is_some_and(|v| v != false);
        let note = match reason {
            "clustered" if explicit => "clustered: asked for".to_string(),
            "clustered" => format!("clustered: {triangles} source triangles, {} placed in the scene", self.placed),
            "small" => format!("small: {triangles} source triangles"),
            "light scene" => format!("light scene: {} source triangles placed", self.placed),
            other => other.to_string(),
        };
        self.choices.insert(slot, note);
        Ok(reason)
    }

    #[allow(clippy::too_many_arguments)]
    fn choose(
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
        let Some(settings_value) = Settings::resolve(settings)? else {
            return Ok("disabled");
        };
        let Some(u) = self.uses.get(name) else {
            return Ok("unplaced");
        };
        if u.deformed {
            return Ok("animated");
        }
        let model = &data.model;
        if u.blend
            || model.pieces.iter().any(|p| {
                p.material.blend || p.material.color[3] < 0.9999 && p.material.cutoff == 0.
                || p.material.shading.is_some_and(|s|s.transmission()>0.)
            })
        {
            return Ok("transparent");
        }
        // Skinning keeps clusters: nodes carry per-joint bounds and the
        // simplifier keeps weights where the dominant joint changes. Blend
        // shapes move vertices no bound can follow, so they stay conventional.
        if !model.rig.morphs.is_empty() || model.pieces.iter().any(|p| p.morph.is_some()) {
            return Ok("deformed");
        }
        let source = if model.detail.is_some() {
            &data.detail
        } else {
            &data.stream
        };
        let explicit = settings.get("clustered").is_some();
        if !explicit && data.model.detail.is_none() && settings.get("coarseTriangles").is_some(){
            return Ok("single level");
        }
        if let Some(reason) = automatic(source.indices.len() / 3, self.placed).filter(|_| !explicit) {
            return Ok(reason);
        }
        let mut foundation = Packed::new();
        let mut ranges = vec![];
        let mut staged = Vec::<Packed<ModelVertex>>::new();
        let mut built = vec![];
        let mut budget = self.budget;
        budget.support.start_asset(settings_value.near_support_kib * 1024);
        let vertices = &source.vertices;
        for (i, piece) in model.pieces.iter().enumerate() {
            let [first, count] = model
                .detail
                .as_ref()
                .map_or([piece.first, piece.count], |d| d.ranges[i]);
            let input = &source.indices[first as usize..(first + count) as usize];
            let coarse = if model.detail.is_some() {
                piece.count as usize / 3
            } else {
                input.len() / 30
            };
            let Some(mut draft) =
                builder::build(vertices, input, coarse, Settings { skinned: piece.skin.is_some(), cutout: piece.material.cutoff > 0., ..settings_value }, slot, i as u32)
            else {
                ranges.push(foundation.append(vertices, input));
                continue;
            };
            if !budget.reserve(&draft.group, u.placements) {
                return Ok("placed buffer budget");
            }
            let start = foundation.indices.len() as u32;
            if let Some(slot) = piece.material.texture {
                draft.group.materials.push(slot)
            }
            for j in 0..draft.group.roots as usize {
                foundation.set(
                    vertices,
                    &draft.indices[j],
                    &mut draft.group.nodes[j],
                    0,
                    base_first,
                );
            }
            ranges.push([start, foundation.indices.len() as u32 - start]);
            if piece.material.cutoff==0. {
                foundation.preserve(vertices,&draft.indices,&mut draft.group,base_first,&mut budget.support,settings_value.contour_support);
            }
            // A cutout's apex levels kept its covered area against the roots.
            for (ids, error) in std::mem::take(&mut draft.apex) {
                let [at, count] = foundation.append(vertices, &ids);
                draft.group.apex.push(Apex { first: base_first + at, count, error });
            }
            for n in 0..draft.group.nodes.len() {
                let children = draft.group.nodes[n].child_range();
                if children.is_empty() {
                    continue;
                }
                // The transfer target is soft. An indivisible sibling set
                // may be larger. A parent can never be only partly replaced.
                let need = children
                    .clone()
                    .map(|i| draft.indices[i].len() * (4 + std::mem::size_of::<ModelVertex>()))
                    .sum::<usize>();
                if staged
                    .last()
                    .is_none_or(|last| last.bytes() + need > settings_value.page_kib * 1024)
                {
                    if page_start as usize + staged.len() >= 1056 {
                        return Ok("page budget");
                    }
                    staged.push(Packed::new());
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
        if !explicit && ranges.iter().map(|r|r[1] as usize).sum::<usize>() * 2 > source.indices.len() {
            return Ok("locked borders");
        }
        budget.vertices = budget
            .vertices
            .saturating_sub(data.stream.vertices.len() + data.detail.vertices.len())
            + foundation.vertices.len()
            + staged.iter().map(|p| p.vertices.len()).sum::<usize>();
        budget.indices = budget
            .indices
            .saturating_sub(data.stream.indices.len() + data.detail.indices.len())
            + foundation.indices.len()
            + staged.iter().map(|p| p.indices.len()).sum::<usize>();
        if budget.vertices > crate::scene::MAX_VERTICES
            || budget.indices > crate::scene::MAX_INDICES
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
) -> Result<Option<(Mesh, Mesh, Group)>, String> {
    let Some(options) = Settings::resolve(settings)? else {
        return Ok(None);
    };
    if placements == 0 || high.indices.len() < 2048 * 3 && settings.get("clustered").is_none() {
        return Ok(None);
    }
    let Some(Draft { mut group, indices, apex }) = builder::build(
        &high.verts,
        &high.indices,
        low.indices.len() / 3,
        options,
        slot,
        0,
    ) else {
        return Ok(None);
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
        return Ok(None);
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
    if settings.get("clustered").is_none() && root.indices.len() * 2 > high.indices.len() {
        return Ok(None);
    }
    if !settings["parts"].as_array().is_some_and(|parts|parts.iter().any(|p|p["leaves"].as_bool()==Some(true))) {
        root.preserve(&high.verts,&indices,&mut group,base,&mut next.support,options.contour_support);
    }
    // Instanced prototypes keep their roots as the floor. Their foundation
    // suffix is the near-only support range of the scenery cluster.
    drop(apex);
    next.vertices += root.vertices.len() + rest.vertices.len();
    next.indices += root.indices.len() + rest.indices.len();
    if next.vertices > crate::scene::MAX_VERTICES / 2
        || next.indices > crate::scene::MAX_INDICES / 2
    {
        return Ok(None);
    }
    *budget = next;
    Ok(Some((root.mesh(), rest.mesh(), group)))
}
