use super::*;
use std::collections::{BTreeMap, BTreeSet};
use world::{Project, Visual};

/// Visual detail pages use IDs outside the visibility shader's 32-bit request
/// mask. They have independent request state and use the same verified stream.
pub const FIRST_DETAIL: u32 = 32;
struct Cook<'a> {
    project: &'a Project,
    clusters: crate::refinement::Models,
    models: BTreeMap<String, Imported>,
    prototypes: &'a BTreeMap<String, Mesh>,
    catalog: &'a mut Catalog,
    base: &'a mut Stream,
    details: BTreeMap<u32, Stream>,
    known: BTreeMap<String, u32>,
    vertices: usize,
    indices: usize,
    deltas: usize,
}
impl Cook<'_> {
    fn part(&mut self, v: &Visual) -> Result<(), String> {
        if v.kind != "group" {
            let key = if let Some(name) = &v.asset {
                format!("asset/{name}")
            } else {
                shape::key(v)
            };
            let slot = if let Some(&slot) = self.known.get(&key) {
                slot
            } else {
                let mut data = if let Some(name) = &v.asset {
                    if let Some(asset) = self.models.remove(name) {
                        asset
                    } else if let Some(mesh) = self.prototypes.get(name) {
                        prototype(name, mesh)?
                    } else {
                        return Err(format!("missing cooked Visual asset {name}"));
                    }
                } else {
                    shape::build(v)?
                };
                let native = self.project.budgets().is_native();
                data.model.validate_for(&data.stream, native)?;
                data.model.validate_detail_for(&data.detail, native)?;
                // Identity excludes atlas slots and proxy boxes. Compute it
                // before optional hierarchy construction changes the mesh.
                data.model.mesh_id = data.mesh_id();
                if matches!(v.kind.as_str(), "model" | "mesh" | "torus" | "tube") {
                    for (i, p) in data.model.pieces.iter_mut().enumerate() {
                        let (g, range) = if let Some(detail) = &data.model.detail {
                            (&data.detail, detail.ranges[i])
                        } else {
                            (&data.stream, [p.first, p.count])
                        };
                        p.boxes = proxy::build(p, g, range);
                    }
                }
                if let Some(name) = &v.asset {
                    let slot = self.catalog.models.len() as u32;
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
                        FIRST_DETAIL + self.details.len() as u32,
                        &mut data,
                        &mut self.catalog.hierarchy,
                        &mut self.details,
                    )?;
                    if reason != "clustered" {
                        self.catalog.conventional.insert(slot, reason.into());
                    }
                }
                self.vertices += data.stream.vertices.len() + data.detail.vertices.len();
                self.indices += data.stream.indices.len() + data.detail.indices.len();
                self.deltas += data.stream.deltas.len() + data.detail.deltas.len();
                let geom = self.project.budgets().geometry;
                if self.vertices > geom.vertices
                    || self.indices > geom.indices
                {
                    return Err(format!(
                        "visual geometry budget exceeded: observed {} vertices (limit {}) and {} indices (limit {})",
                        self.vertices, geom.vertices, self.indices, geom.indices
                    ));
                }
                if self.deltas > max_morph_deltas(native)
                    || self.base.keys.len() + data.stream.keys.len() > MAX_KEYS
                {
                    return Err("visual geometry or animation budget exceeded".into());
                }
                data.model.vertex_base = self.base.vertices.len() as u32;
                data.model.vertex_count = data.stream.vertices.len() as u32;
                data.model.detail_vertex_count = data.detail.vertices.len() as u32;
                if let Some(detail) = &mut data.model.detail {
                    detail.page = FIRST_DETAIL + self.details.len() as u32;
                    self.details.insert(detail.page, data.detail);
                }
                let start = self.base.vertices.len() as u32;
                let key_base = self.base.keys.len() as u32;
                for p in &mut data.model.pieces {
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
                self.base
                    .indices
                    .extend(data.stream.indices.into_iter().map(|i| start + i));
                self.base.vertices.extend(data.stream.vertices);
                self.base.keys.extend(data.stream.keys);
                self.base.deltas.extend(data.stream.deltas);
                let slot = self.catalog.models.len() as u32;
                self.catalog.models.push(data.model);
                self.known.insert(key, slot);
                slot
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
            if let Some(binding)=&v.deformation && binding.resolve(self.project)?.is_some(){
                let model=&self.catalog.models[slot as usize];
                binding.check_mesh(&model.mesh_id,model.vertex_count,model.detail_vertex_count)?;
            }
            self.catalog.slots.push(slot);
            if self.catalog.slots.len() > max_parts(self.project.budgets().is_native()) {
                return Err("too many placed visual parts".into());
            }
        }
        for child in &v.parts {
            self.part(child)?;
        }
        Ok(())
    }
}

pub fn compile(
    project: &Project,
    prototypes: &BTreeMap<String, Mesh>,
    models: BTreeMap<String, Imported>,
    catalog: &mut Catalog,
    base: &mut Stream,
) -> Result<BTreeMap<u32, Stream>, String> {
    let mut c = Cook {
        project,
        clusters: crate::refinement::Models::new(project, &models),
        models,
        prototypes,
        catalog,
        base,
        details: BTreeMap::new(),
        known: BTreeMap::new(),
        vertices: 0,
        indices: 0,
        deltas: 0,
    };
    for e in &project.scene.entities {
        if let Some(v) = &e.components.visual {
            v.validate(project)
                .and_then(|_| c.part(v))
                .map_err(|err| format!("{} Visual: {err}", e.id))?;
        }
    }
    let native = project.budgets().is_native();
    c.base.validate_for(native)?;
    c.catalog.validate_for(c.base, native)?;
    let geom = project.budgets().geometry;
    let page_limit = crate::refinement::Limits::for_native(native).detail_pages;
    let total_v = c.base.vertices.len() + c.details.values().map(|s| s.vertices.len()).sum::<usize>();
    let total_i = c.base.indices.len() + c.details.values().map(|s| s.indices.len()).sum::<usize>();
    if c.details.len() > page_limit || total_v > geom.vertices || total_i > geom.indices {
        return Err(format!(
            "visual geometry or page budget exceeded: {} pages (limit {page_limit}), {total_v} vertices (limit {}), {total_i} indices (limit {})",
            c.details.len(),
            geom.vertices,
            geom.indices
        ));
    }
    Ok(c.details)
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
