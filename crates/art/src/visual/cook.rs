use super::*;
use crate::scene::foundation;
use std::collections::{BTreeMap, BTreeSet};
use world::{Project, Visual};

/// Visual detail pages use IDs outside the visibility shader's 32-bit request
/// mask. They have independent request state and use the same verified stream.
pub const FIRST_DETAIL: u32 = 32;
/// The least geometry, in bytes, for which a model that only cells place gets
/// a page of its own. A smaller one costs a request and saves nothing.
const OWN_PAGE: usize = 16 << 10;
struct Cook<'a> {
    project: &'a Project,
    clusters: crate::refinement::Models,
    models: BTreeMap<String, Imported>,
    prototypes: &'a BTreeMap<String, Mesh>,
    catalog: &'a mut Catalog,
    base: &'a mut Stream,
    details: BTreeMap<u32, Stream>,
    /// The rig of every imported model, which has its identity and boxes.
    rigs: BTreeMap<String, Result<String, String>>,
    known: BTreeMap<String, u32>,
    /// For each part in order, whether it has baked light and is made later.
    lit: Vec<bool>,
    vertices: usize,
    indices: usize,
    max_clustered_vertices: usize,
    max_clustered_indices: usize,
    deltas: usize,
    /// Pages that load and leave with the cells that place their models.
    /// They don't count as resident geometry.
    cell_pages: BTreeSet<u32>,
}
/// Check a model and give it its identity, which excludes atlas slots and
/// boxes, and boxes if it takes any. Returns the identity of its rig.
fn identify(data: &mut Imported, (mesh_id, rig_id): (String, String), native: bool, boxes: bool) -> Result<String, String> {
    data.model.validate_for(&data.stream, native)?;
    data.model.validate_detail_for(&data.detail, native)?;
    data.model.mesh_id = mesh_id;
    for (i, p) in data.model.pieces.iter_mut().enumerate().filter(|_| boxes) {
        let (g, range) = match &data.model.detail {
            Some(detail) => (&data.detail, detail.ranges[i]),
            None => (&data.stream, [p.first, p.count]),
        };
        (p.boxes, p.slopes) = proxy::build(p, g, range);
    }
    Ok(rig_id)
}
impl Cook<'_> {
    /// Put one mesh into the catalog, and into the resident stream or, with
    /// `cell`, on a page of its own if that is worth it.
    fn add(&mut self, v: &Visual, key: String, mut data: Imported, clusters: bool, cell: bool) -> Result<u32, String> {
        let native = self.project.budgets().is_unlimited();
        // A lit copy is a mesh of its own and leaves the file's to the others.
        let rig_id = match v.asset.as_ref().filter(|_| clusters).and_then(|name| self.rigs.remove(name)) {
            Some(ready) => ready?,
            None => {
                let ids = data.mesh_ids();
                identify(&mut data, ids, native, matches!(v.kind.as_str(), "model" | "mesh" | "torus" | "tube"))?
            }
        };
        if let Some(asset) = v.asset.as_ref().and_then(|name| self.project.assets.get(name)) {
            let fault = |e| format!("model {}: {e}", v.asset.as_deref().unwrap_or_default());
            if !data.adopt_pin(asset, &rig_id).map_err(fault)? {
                clips::Precision::read(&asset.settings).and_then(|p| data.pack_clips(&p)).map_err(fault)?;
            }
        }
        let mut clustered = false;
        if let Some(name) = v.asset.as_ref().filter(|_| clusters) {
            let slot = self.catalog.models.len() as u32;
            let page_start = FIRST_DETAIL + self.details.len() as u32;
            let settings = self
                .project
                .assets
                .get(name)
                .map_or(&serde_json::Value::Null, |v| &v.settings);
            let reason = self.clusters.cook(
                name,
                settings,
                slot,
                self.base.indices.len() as u32,
                page_start,
                &mut data,
                &mut self.catalog.hierarchy,
                &mut self.details,
            )?;
            clustered = reason == "clustered";
            if clustered {
                let page_end = FIRST_DETAIL + self.details.len() as u32;
                for page_id in page_start..page_end {
                    if let Some(page) = self.details.get(&page_id) {
                        self.max_clustered_vertices =
                            self.max_clustered_vertices.max(page.vertices.len());
                        self.max_clustered_indices =
                            self.max_clustered_indices.max(page.indices.len());
                    }
                }
            } else {
                self.catalog.conventional.insert(slot, reason.into());
            }
        }
        // Clusters already come and go page by page. Blend shapes
        // address their vertices in a buffer that never changes.
        let bytes = std::mem::size_of_val(&data.stream.vertices[..]) + std::mem::size_of_val(&data.stream.indices[..]);
        let own = cell
            && !clustered
            && bytes >= OWN_PAGE
            && data.stream.deltas.is_empty()
            && data.detail.deltas.is_empty()
            && self.details.len() + 2 <= crate::refinement::Limits::for_native(native).detail_pages;
        if !own {
            self.vertices += data.stream.vertices.len() + data.detail.vertices.len();
            self.indices += data.stream.indices.len() + data.detail.indices.len();
        }
        self.deltas += data.stream.deltas.len() + data.detail.deltas.len();
        let geom = self.project.budgets().geometry;
        let resident_v = self.vertices.saturating_add(self.max_clustered_vertices);
        let resident_i = self.indices.saturating_add(self.max_clustered_indices);
        if resident_v > geom.vertices || resident_i > geom.indices {
            return Err(format!(
                "visual geometry budget exceeded: resident floor {resident_v} vertices (limit {}) and {resident_i} indices (limit {})",
                geom.vertices, geom.indices
            ));
        }
        if self.deltas > max_morph_deltas(native)
            || self.base.keys.len() + data.stream.keys.len() > max_keys(native)
            || self.base.packed.len() + data.stream.packed.len() > max_packed(native)
        {
            return Err("visual geometry or animation budget exceeded".into());
        }
        // Lit copies share one table of coordinates, so they stay together.
        let large = clusters && !own && foundation::weight(&data.stream) >= foundation::LARGE;
        if large {
            foundation::pad(self.base);
        }
        let ends = |s: &Stream| [s.vertices.len(), s.indices.len(), s.keys.len(), s.packed.len(), s.deltas.len(), 0].map(|n| n as u32);
        let from = ends(self.base);
        data.model.vertex_base = if own { 0 } else { self.base.vertices.len() as u32 };
        data.model.vertex_count = data.stream.vertices.len() as u32;
        data.model.detail_vertex_count = data.detail.vertices.len() as u32;
        if let Some(detail) = &mut data.model.detail {
            detail.page = FIRST_DETAIL + self.details.len() as u32;
            self.details.insert(detail.page, data.detail);
            if own {
                self.cell_pages.insert(detail.page);
            }
        }
        let start = self.base.vertices.len() as u32;
        let key_base = self.base.keys.len() as u32;
        for p in data.model.pieces.iter_mut().filter(|_| !own) {
            p.first += self.base.indices.len() as u32;
            if let Some(span) = &mut p.morph {
                span.vertex += start;
                span.first += self.base.deltas.len() as u32;
            }
        }
        for channel in data
            .model
            .rig
            .clips
            .iter_mut()
            .flat_map(|c| &mut c.channels)
        {
            channel.first += key_base;
        }
        for span in data.model.rig.packed.iter_mut().filter(|s| s[1] > 0) {
            span[0] += self.base.packed.len() as u32;
        }
        self.base.keys.append(&mut data.stream.keys);
        self.base.packed.append(&mut data.stream.packed);
        if own {
            for p in data.model.pieces.iter().filter(|p| p.material.shading.is_some_and(|s| s.transmission() > 0.)) {
                bodies::arrange(&data.stream.vertices, &mut data.stream.indices[p.first as usize..][..p.count as usize]);
            }
            let page = FIRST_DETAIL + self.details.len() as u32;
            data.model.page = Some(page);
            self.cell_pages.insert(page);
            self.details.insert(page, std::mem::take(&mut data.stream));
        }
        self.base
            .indices
            .extend(data.stream.indices.into_iter().map(|i| start + i));
        self.base.vertices.extend(data.stream.vertices);
        self.base.deltas.extend(data.stream.deltas);
        let slot = self.catalog.models.len() as u32;
        if large {
            foundation::pad(self.base);
            self.catalog.shares.push(foundation::Share { slot, from, to: ends(self.base) });
        }
        self.catalog.models.push(data.model);
        self.known.insert(key, slot);
        Ok(slot)
    }
    /// `cell` tells that only the cells of a streamed world place this part,
    /// unless the scene itself has placed the same model before.
    fn part(&mut self, v: &Visual, cell: bool) -> Result<(), String> {
        if self.lit.get(self.catalog.slots.len()) == Some(&true) && v.kind != "group" {
            self.catalog.slots.push(0);
        } else if v.kind != "group" {
            let key = v.geometry_key();
            let slot = if let Some(&slot) = self.known.get(&key) {
                slot
            } else {
                let data = if let Some(asset) = v.asset.as_ref().and_then(|name| self.models.remove(name)) {
                    asset
                } else {
                    let mut data = match &v.asset {
                        Some(name) => prototype(name, self.prototypes.get(name).ok_or_else(|| format!("missing cooked Visual asset {name}"))?)?,
                        None => shape::build(v)?,
                    };
                    // As the models above: more than one group may hold it.
                    pack::snap([&mut data.stream.vertices[..], &mut data.detail.vertices[..]]);
                    data
                };
                self.add(v, key, data, true, cell)?
            };
            if let Some(clip) = &v.clip {
                let rig = &self.catalog.models[slot as usize].rig;
                if !rig.clips.iter().any(|c| &c.name == clip) {
                    return Err(format!(
                        "unknown clip {clip}. Available clips: {:?}",
                        rig.clips
                            .iter()
                            .map(|c| c.name.as_str())
                            .collect::<Vec<_>>()
                    ));
                }
            }
            self.catalog.slots.push(slot);
            if self.catalog.slots.len() > max_parts(self.project.budgets().is_unlimited()) {
                return Err("too many placed visual parts".into());
            }
        }
        for child in &v.parts {
            self.part(child, cell)?;
        }
        Ok(())
    }
}

/// Whether one joint alone carries every triangle of a piece, at all levels of
/// detail.
fn one_joint(data: &Imported, i: usize) -> bool {
    let holds = |stream: &Stream, [first, count]: [u32; 2]| {
        let of = |i: u32| stream.vertices.get(i as usize).filter(|v| v.weights[0] == 255).map(|v| v.joints[0]);
        stream.indices.get(first as usize..(first + count) as usize).is_some_and(|ids| {
            ids.chunks_exact(3).all(|t| of(t[0]).is_some_and(|j| of(t[1]) == Some(j) && of(t[2]) == Some(j)))
        })
    };
    let piece = &data.model.pieces[i];
    piece.skin.is_some()
        && holds(&data.stream, [piece.first, piece.count])
        && (0..=data.model.steps.len()).all(|step| holds(&data.detail, data.model.range(step as u8, i)))
}
pub fn compile(
    project: &Project,
    prototypes: &BTreeMap<String, Mesh>,
    models: BTreeMap<String, Imported>,
    catalog: &mut Catalog,
    base: &mut Stream,
) -> Result<BTreeMap<u32, Stream>, String> {
    compile_lit(project, prototypes, models, catalog, base, usize::MAX, &crate::work::Bare, None).map(|made| made.0)
}
/// Like [`compile`], with the forests of models from the shelf where it has
/// them, and with room for baked light on the parts that can have it.
/// The entities of `project` from `placed` on stand for models that streamed
/// cells place. What only they use gets pages that need not all be loaded.
#[allow(clippy::too_many_arguments)]
pub fn compile_lit(
    project: &Project,
    prototypes: &BTreeMap<String, Mesh>,
    mut models: BTreeMap<String, Imported>,
    catalog: &mut Catalog,
    base: &mut Stream,
    placed: usize,
    shelf: &dyn crate::work::Shelf,
    light: Option<&room::Ask>,
) -> Result<(BTreeMap<u32, Stream>, room::Room), String> {
    let native = project.budgets().is_unlimited();
    let rigs = std::sync::Mutex::new(BTreeMap::new());
    crate::work::each(models.iter_mut().collect::<Vec<_>>().into_iter(), |(name, data)| {
        // A pin names the model file, so its identity comes before the vertices move.
        let ids = data.mesh_ids();
        pack::snap([&mut data.stream.vertices[..], &mut data.detail.vertices[..]]);
        for i in 0..data.model.pieces.len() {
            data.model.pieces[i].one_joint = one_joint(data, i);
        }
        let rig = identify(data, ids, native, true);
        rigs.lock().expect("identities").insert(name.clone(), rig);
    });
    let mut made = room::Room::default();
    let mut meshes = vec![];
    let mut parts = vec![];
    let clusters = crate::refinement::Models::new(project, &models, shelf);
    let stands = if light.is_some() { room::placed(project)? } else { vec![] };
    if let Some(ask) = light {
        ask.check()?;
        let mut keys = room::Meshes::new();
        let mut shapes: BTreeMap<String, Result<Imported, String>> = BTreeMap::new();
        for (slot, part) in stands.iter().enumerate() {
            let v = part.visual;
            let mut find = || {
                let world = part.world.clone()?;
                v.validate(project)?;
                room::covered(project, v)?;
                let data = match v.asset.as_ref().and_then(|name| models.get(name)) {
                    Some(data) => data,
                    None => shapes
                        .entry(v.geometry_key())
                        .or_insert_with(|| {
                            let mut data = match &v.asset {
                                Some(name) => prototype(name, prototypes.get(name).ok_or("its model is missing")?)?,
                                None => shape::build(v)?,
                            };
                            // Vertices part along the charts, and may land in two groups.
                            pack::snap([&mut data.stream.vertices[..], &mut data.detail.vertices[..]]);
                            Ok(data)
                        })
                        .as_ref()
                        .map_err(String::clone)?,
                };
                // Clusters bring vertices of their own, which have no place in
                // the atlas. Whoever asked for them keeps them.
                if let Some((name, asset)) = v.asset.as_ref().and_then(|name| project.assets.get_key_value(name))
                    && clusters.wanted(name, &asset.settings, data)?.is_ok()
                {
                    return Err(room::CLUSTERED.into());
                }
                let steps = room::scale(world, v, data.model.correction.as_ref());
                let mesh = keys
                    .entry(room::key(v, steps))
                    .or_insert_with(|| {
                        let mesh = room::lit(data, steps, ask)?;
                        meshes.push(mesh);
                        Ok(meshes.len() - 1)
                    })
                    .clone()?;
                Ok((slot as u32, part, world, mesh))
            };
            match find() {
                Ok(found) => parts.push(found),
                Err(why) => made.left.push(room::Left { entity: part.entity.into(), part: part.part, why }),
            }
        }
    }
    let mut lit = vec![false; stands.len()];
    parts.iter().for_each(|p| lit[p.0 as usize] = true);
    let mut c = Cook {
        project,
        clusters,
        models,
        prototypes,
        catalog,
        base,
        details: BTreeMap::new(),
        rigs: rigs.into_inner().expect("identities"),
        known: BTreeMap::new(),
        lit,
        vertices: 0,
        indices: 0,
        max_clustered_vertices: 0,
        max_clustered_indices: 0,
        deltas: 0,
        cell_pages: BTreeSet::new(),
    };
    for (i, e) in project.scene.entities.iter().enumerate() {
        if let Some(v) = &e.components.visual {
            v.validate(project)
                .and_then(|_| c.part(v, i >= placed))
                .map_err(|err| format!("{} Visual: {err}", e.id))?;
        }
    }
    if let Some(ask) = light.filter(|_| !parts.is_empty()) {
        let (mut found, blocks) = room::arrange(&parts, &meshes, c.catalog.slots.len(), ask)?;
        // All of them stand together, so their coordinates do too.
        found.first = c.base.vertices.len() as u32;
        let mut slots = vec![u32::MAX; meshes.len()];
        for &(slot, part, _, mesh) in &parts {
            if slots[mesh] == u32::MAX {
                let m = &mut meshes[mesh];
                made.coordinates.append(&mut m.coordinates);
                slots[mesh] = c.add(part.visual, format!("lit/{mesh}"), std::mem::take(&mut m.data), false, false)?;
            }
            c.catalog.slots[slot as usize] = slots[mesh];
        }
        found.count = made.coordinates.len() as u32;
        found.page = FIRST_DETAIL + c.details.len() as u32;
        c.catalog.light = Some(found);
        made.blocks = blocks;
    }
    c.base.validate_for(native)?;
    c.catalog.validate_for(c.base, native)?;
    let geom = project.budgets().geometry;
    let page_limit = crate::refinement::Limits::for_native(native).detail_pages;
    // Clusters and the models of cells come and go, so any one of their pages
    // has to fit beside the geometry that stays.
    let mut pooled = c.cell_pages.clone();
    pooled.extend(c.catalog.hierarchy.iter().flat_map(|g| g.spans().map(|s| s[0])).filter(|&page| page != 0));
    let mut fixed_v = c.base.vertices.len();
    let mut fixed_i = c.base.indices.len();
    let mut largest_v = 0usize;
    let mut largest_i = 0usize;
    for (page_id, stream) in &c.details {
        if pooled.contains(page_id) {
            largest_v = largest_v.max(stream.vertices.len());
            largest_i = largest_i.max(stream.indices.len());
        } else {
            fixed_v = fixed_v.saturating_add(stream.vertices.len());
            fixed_i = fixed_i.saturating_add(stream.indices.len());
        }
    }
    let resident_v = fixed_v.saturating_add(largest_v);
    let resident_i = fixed_i.saturating_add(largest_i);
    if c.details.len() + usize::from(c.catalog.light.is_some()) > page_limit || resident_v > geom.vertices || resident_i > geom.indices {
        return Err(format!(
            "visual geometry or page budget exceeded: {} pages (limit {page_limit}), resident floor {resident_v} vertices (limit {}), {resident_i} indices (limit {})",
            c.details.len(),
            geom.vertices,
            geom.indices
        ));
    }
    Ok((c.details, made))
}

/// Older Fab prototypes retain their assigned material layers and UV repeats
/// when attached to a moving entity. Each surface has one index range.
fn prototype(name: &str, mesh: &Mesh) -> Result<Imported, String> {
    let mut out = Imported::default();
    out.model.source = name.into();
    let mut classes = BTreeSet::new();
    for v in &mesh.verts {
        let mut vertex = ModelVertex::new(
            Vec3::from_array(v.pos),
            vec3(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32),
            vec2(v.uv[0] as f32, v.uv[1] as f32) * (v.finish[3].max(1) as f32 / 65535.),
        );
        vertex.color = [v.color[0], v.color[1], v.color[2], 255];
        classes.insert(v.finish[2]);
        out.stream.vertices.push(vertex);
    }
    for class in classes {
        let start = out.stream.indices.len();
        for triangle in mesh.indices.chunks_exact(3) {
            if mesh.verts[triangle[0] as usize].finish[2] == class {
                out.stream.indices.extend(triangle);
            }
        }
        if out.stream.indices.len() == start {
            continue;
        }
        let mut piece = Piece::measure(&out.stream, start)?;
        if (32..64).contains(&class) {
            piece.material.texture = Some((class - 32) as u32);
            piece.material.roughness = 1.;
            piece.material.metallic = 1.;
        }
        out.model.pieces.push(piece);
    }
    Ok(out)
}
