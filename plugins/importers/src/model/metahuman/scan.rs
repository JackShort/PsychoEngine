//! Read-only inventory of an archive before any geometry is cooked. The
//! plan chooses files, levels of detail, blend shapes and materials from it.
use super::*;
use ufbx as f;

#[derive(Default, Clone)]
pub(super) struct Section {
    pub material: String,
    pub triangles: usize,
}
#[derive(Default, Clone)]
pub(super) struct MeshInfo {
    pub name: String,
    /// Nearest first. Used for level-of-detail markers on parent groups.
    pub ancestors: Vec<String>,
    /// Position below an FBX level-of-detail group, if any.
    pub group_slot: Option<usize>,
    pub sections: Vec<Section>,
    pub vertices: usize,
    pub joints: usize,
    pub max_influences: usize,
    pub over_four: usize,
    pub shapes: Vec<String>,
}
#[derive(Default)]
pub(super) struct ModelFile {
    pub path: String,
    pub meshes: Vec<MeshInfo>,
    pub joints: BTreeSet<String>,
    pub nodes: BTreeSet<String>,
    pub clips: Vec<String>,
}
#[derive(Default)]
pub(super) struct Inventory {
    pub models: Vec<ModelFile>,
    pub textures: Vec<String>,
    pub dna: Vec<String>,
    pub grooms: Vec<String>,
    pub other: Vec<String>,
}

fn extension(path: &str) -> String {
    FilePath::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn fbx(path: &str, bytes: &[u8]) -> Result<ModelFile> {
    let limit = || f::AllocatorOpts {
        memory_limit: 2usize.saturating_mul(1024 * 1024 * 1024),
        allocation_limit: 16_000_000,
        ..Default::default()
    };
    let scene = f::load_memory(
        bytes,
        f::LoadOpts {
            ignore_embedded: true,
            load_external_files: false,
            ignore_missing_external_files: true,
            clean_skin_weights: true,
            node_depth_limit: 512,
            temp_allocator: limit(),
            result_allocator: limit(),
            file_format: f::FileFormat::Fbx,
            ..Default::default()
        },
    )
    .map_err(|e| anyhow::anyhow!("FBX load failed for {path}: {e:?}"))?;
    ensure!(
        scene.nodes.len() <= MAX_NODES && scene.meshes.len() <= MAX_NODES,
        "FBX {path} exceeds the node budget"
    );
    let mut out = ModelFile {
        path: path.into(),
        clips: scene
            .anim_stacks
            .iter()
            .map(|s| s.element.name.trim().to_string())
            .collect(),
        ..Default::default()
    };
    let names = scene
        .nodes
        .iter()
        .map(|n| {
            (
                n.element.typed_id,
                (
                    n.element.name.to_string(),
                    n.parent.as_ref().map(|p| p.element.typed_id),
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    for node in &scene.nodes {
        out.nodes.insert(node.element.name.to_string());
        if node.bone.is_some() {
            out.joints.insert(node.element.name.to_string());
        }
        let Some(mesh) = node.mesh.as_deref() else {
            continue;
        };
        let mut info = MeshInfo {
            name: node.element.name.to_string(),
            vertices: mesh.num_vertices,
            ..Default::default()
        };
        let mut up = node.parent.as_ref().map(|p| p.element.typed_id);
        while let Some(id) = up {
            let (label, next) = &names[&id];
            info.ancestors.push(label.clone());
            up = *next;
        }
        if let Some(parent) = node.parent.as_ref() {
            if parent.attrib_type == f::ElementType::LodGroup {
                info.group_slot = parent
                    .children
                    .iter()
                    .position(|c| c.element.typed_id == node.element.typed_id);
            }
        }
        let mut counts = BTreeMap::<usize, usize>::new();
        for (i, face) in mesh.faces.iter().enumerate() {
            if face.num_indices >= 3 {
                let slot = mesh.face_material.get(i).copied().unwrap_or(0) as usize;
                *counts.entry(slot).or_default() += face.num_indices as usize - 2;
            }
        }
        for (slot, triangles) in counts {
            let material = node
                .materials
                .get(slot)
                .or_else(|| node.materials.first())
                .map_or_else(|| "default".to_string(), |m| m.element.name.to_string());
            info.sections.push(Section {
                material,
                triangles,
            });
        }
        if let Some(skin) = mesh.skin_deformers.first() {
            info.joints = skin.clusters.len();
            for cluster in &skin.clusters {
                if let Some(bone) = cluster.bone_node.as_deref() {
                    out.joints.insert(bone.element.name.to_string());
                }
            }
            for v in &skin.vertices {
                let n = v.num_weights as usize;
                info.max_influences = info.max_influences.max(n);
                info.over_four += (n > 4) as usize;
            }
        }
        info.shapes = mesh
            .blend_deformers
            .iter()
            .flat_map(|d| d.channels.iter())
            .filter(|c| !c.keyframes.is_empty())
            .map(|c| c.element.name.to_string())
            .collect();
        out.meshes.push(info);
    }
    Ok(out)
}

fn gltf_file(files: &Files, path: &str) -> Result<ModelFile> {
    let doc = gltf::Gltf::from_slice_without_validation(&files[path])
        .with_context(|| format!("glTF load failed for {path}"))?;
    let mut out = ModelFile {
        path: path.into(),
        clips: doc
            .animations()
            .map(|a| a.name().unwrap_or("").trim().to_string())
            .collect(),
        ..Default::default()
    };
    let mut parents = BTreeMap::new();
    for node in doc.nodes() {
        out.nodes.insert(node.name().unwrap_or("").to_string());
        for child in node.children() {
            parents.insert(child.index(), node.index());
        }
    }
    let labels = doc
        .nodes()
        .map(|n| n.name().unwrap_or("").to_string())
        .collect::<Vec<_>>();
    for skin in doc.skins() {
        out.joints
            .extend(skin.joints().map(|j| j.name().unwrap_or("").to_string()));
    }
    for node in doc.nodes() {
        let Some(mesh) = node.mesh() else { continue };
        let mut info = MeshInfo {
            name: node.name().unwrap_or("").to_string(),
            joints: node.skin().map_or(0, |s| s.joints().count()),
            max_influences: 4,
            ..Default::default()
        };
        let mut up = parents.get(&node.index());
        while let Some(&i) = up {
            info.ancestors.push(labels[i].clone());
            up = parents.get(&i);
        }
        for p in mesh.primitives() {
            let count = p
                .indices()
                .or_else(|| p.get(&gltf::Semantic::Positions))
                .map_or(0, |a| a.count());
            info.vertices += p.get(&gltf::Semantic::Positions).map_or(0, |a| a.count());
            if p.get(&gltf::Semantic::Joints(1)).is_some() {
                info.max_influences = 8;
            }
            info.sections.push(Section {
                material: p.material().name().unwrap_or("default").to_string(),
                triangles: count / 3,
            });
        }
        let width = mesh
            .primitives()
            .next()
            .map_or(0, |p| p.morph_targets().len());
        let extras = mesh
            .extras()
            .as_ref()
            .and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok())
            .unwrap_or_default();
        info.shapes = (0..width)
            .map(|t| {
                extras["targetNames"][t]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        out.meshes.push(info);
    }
    Ok(out)
}

impl Inventory {
    pub fn read(files: &Files) -> Result<Self> {
        let mut out = Self::default();
        for (path, bytes) in files {
            if path.contains("__MACOSX") {
                continue;
            }
            match extension(path).as_str() {
                "fbx" => out.models.push(fbx(path, bytes)?),
                "glb" | "gltf" => out.models.push(gltf_file(files, path)?),
                "png" | "jpg" | "jpeg" | "tga" | "webp" => out.textures.push(path.clone()),
                "dna" => out.dna.push(path.clone()),
                "abc" => out.grooms.push(path.clone()),
                "bin" => {}
                _ => out.other.push(path.clone()),
            }
        }
        Ok(out)
    }
}

/// Raw per-vertex skinning weights (up to all source influences) extracted from
/// a selected FBX or glTF mesh node for 8-influence sidecar cooking.
pub(super) struct RawSkin8Mesh {
    pub name: String,
    pub cluster_joints: Vec<String>,
    pub vertices: Vec<Vec<(u16, f32)>>,
    pub source_max_influences: u16,
    pub source_vertices_over_four: u32,
    pub source_vertices_over_eight: u32,
}

pub(super) fn extract_skin8_fbx(
    path: &str,
    bytes: &[u8],
    wanted: Option<&BTreeSet<String>>,
) -> Result<Vec<RawSkin8Mesh>> {
    let limit = || f::AllocatorOpts {
        memory_limit: 2usize.saturating_mul(1024 * 1024 * 1024),
        allocation_limit: 16_000_000,
        ..Default::default()
    };
    let scene = f::load_memory(
        bytes,
        f::LoadOpts {
            ignore_embedded: true,
            ignore_animation: true,
            load_external_files: false,
            ignore_missing_external_files: true,
            clean_skin_weights: true,
            node_depth_limit: 512,
            temp_allocator: limit(),
            result_allocator: limit(),
            file_format: f::FileFormat::Fbx,
            ..Default::default()
        },
    )
    .map_err(|e| anyhow::anyhow!("FBX skin8 extract failed for {path}: {e:?}"))?;
    let mut out = Vec::new();
    for node in &scene.nodes {
        let Some(mesh) = node.mesh.as_deref() else {
            continue;
        };
        let name = node.element.name.to_string();
        if wanted.is_some_and(|set| !set.contains(&name)) {
            continue;
        }
        let Some(skin) = mesh.skin_deformers.first() else {
            continue;
        };
        let cluster_joints = skin
            .clusters
            .iter()
            .map(|c| {
                c.bone_node
                    .as_deref()
                    .map_or_else(String::new, |b| b.element.name.to_string())
            })
            .collect::<Vec<_>>();
        let mut vertices = Vec::with_capacity(skin.vertices.len());
        let mut max_inf = 0u16;
        let mut over_four = 0u32;
        let mut over_eight = 0u32;
        for v in &skin.vertices {
            let first = v.weight_begin as usize;
            let end = first.saturating_add(v.num_weights as usize);
            let list = skin.weights.get(first..end).unwrap_or(&[]);
            let mut row = Vec::with_capacity(list.len());
            for w in list {
                let weight = w.weight as f32;
                if weight.is_finite() && weight > 0. {
                    row.push((w.cluster_index as u16, weight));
                }
            }
            let n = row.len();
            max_inf = max_inf.max(n.min(u16::MAX as usize) as u16);
            over_four += (n > 4) as u32;
            over_eight += (n > 8) as u32;
            vertices.push(row);
        }
        out.push(RawSkin8Mesh {
            name,
            cluster_joints,
            vertices,
            source_max_influences: max_inf,
            source_vertices_over_four: over_four,
            source_vertices_over_eight: over_eight,
        });
    }
    Ok(out)
}

pub(super) fn extract_skin8_gltf(
    files: &Files,
    path: &str,
    wanted: Option<&BTreeSet<String>>,
) -> Result<Vec<RawSkin8Mesh>> {
    let doc = gltf::Gltf::from_slice_without_validation(&files[path])
        .with_context(|| format!("glTF skin8 extract failed for {path}"))?;
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    for buf in doc.buffers() {
        let data = match buf.source() {
            gltf::buffer::Source::Bin => doc.blob.clone().unwrap_or_default(),
            gltf::buffer::Source::Uri(uri) => lookup(files, path, uri)
                .map(ToOwned::to_owned)
                .unwrap_or_default(),
        };
        buffers.push(data);
    }
    let mut out = Vec::new();
    for node in doc.nodes() {
        let Some(mesh) = node.mesh() else { continue };
        let Some(skin) = node.skin() else { continue };
        let name = node.name().unwrap_or("").to_string();
        if wanted.is_some_and(|set| !set.contains(&name)) {
            continue;
        }
        let cluster_joints = skin
            .joints()
            .map(|j| j.name().unwrap_or("").to_string())
            .collect::<Vec<_>>();
        let mut vertices = Vec::new();
        let mut max_inf = 0u16;
        let mut over_four = 0u32;
        let mut over_eight = 0u32;
        for p in mesh.primitives() {
            let reader = p.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
            let mut j_sets = Vec::new();
            let mut w_sets = Vec::new();
            for layer in 0..4 {
                match (reader.read_joints(layer), reader.read_weights(layer)) {
                    (Some(j), Some(w)) => {
                        j_sets.push(j.into_u16().collect::<Vec<_>>());
                        w_sets.push(w.into_f32().collect::<Vec<_>>());
                    }
                    _ => break,
                }
            }
            let Some(count) = j_sets.first().map(Vec::len) else {
                continue;
            };
            for vi in 0..count {
                let mut row = Vec::new();
                for (js, ws) in j_sets.iter().zip(&w_sets) {
                    if let (Some(&jv), Some(&wv)) = (js.get(vi), ws.get(vi)) {
                        for (j, w) in jv.into_iter().zip(wv) {
                            if w.is_finite() && w > 0. {
                                row.push((j, w));
                            }
                        }
                    }
                }
                let n = row.len();
                max_inf = max_inf.max(n.min(u16::MAX as usize) as u16);
                over_four += (n > 4) as u32;
                over_eight += (n > 8) as u32;
                vertices.push(row);
            }
        }
        if !vertices.is_empty() {
            out.push(RawSkin8Mesh {
                name,
                cluster_joints,
                vertices,
                source_max_influences: max_inf,
                source_vertices_over_four: over_four,
                source_vertices_over_eight: over_eight,
            });
        }
    }
    Ok(out)
}
