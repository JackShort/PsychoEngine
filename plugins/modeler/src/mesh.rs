//! Imported assets as meshes of the kernel, and back.
use anyhow::{Result, ensure};
use art::visual::{Imported, ModelVertex, Pose, Stream, tangent};
use glam::{DAffine3, DMat4, Mat4, Vec2, Vec3, Vec4};
use pe_importers::model::pipeline::prep::levels::{self, Low};
use crate::kernel::{mesh::{Joint, Mesh, Piece, Set, UvSet}, solid::Solid};
use std::collections::{BTreeMap, HashMap};

/// How many levels an asset has. Number 0 is the finest.
pub fn count(model: &Imported) -> usize {
    if model.model.detail.is_some() { model.model.steps.len() + 2 } else { 1 }
}

/// The triangles of one piece of a level, and the stream that they count in.
pub fn piece(model: &Imported, level: usize, i: usize) -> (&Stream, &[u32]) {
    let coarse = level + 1 >= count(model);
    let p = &model.model.pieces[i];
    let (stream, [first, count]) = if coarse { (&model.stream, [p.first, p.count]) } else { (&model.detail, model.model.range(level as u8, i)) };
    (stream, &stream.indices[first as usize..][..count as usize])
}
/// The vertices of each piece of a level, by their place in its stream, and
/// the triangles between them.
fn pieces(model: &Imported, level: usize) -> (&Stream, Vec<(Vec<u32>, Vec<[u32; 3]>)>) {
    let stream = if level + 1 >= count(model) { &model.stream } else { &model.detail };
    let list = (0..model.model.pieces.len())
        .map(|i| {
            let (mut new, mut own) = (HashMap::new(), vec![]);
            let local: Vec<u32> = piece(model, level, i)
                .1
                .iter()
                .map(|&v| *new.entry(v).or_insert_with(|| { own.push(v); own.len() as u32 - 1 }))
                .collect();
            (own, local.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect())
        })
        .collect();
    (stream, list)
}

/// A model at rest as it is drawn, welded. The material of a surface is the
/// number of its piece.
pub fn solids(model: &Imported) -> Result<Vec<Solid>> {
    Ok(read(model, 0)?.set.model().parts.iter().map(|p| (*p.solid).clone()).collect())
}

/// A level of an asset as meshes. All that hangs on one node and one skin is
/// one piece, or a crack could open where two materials meet. The triangles
/// name the piece of the asset that they belong to as their material.
pub struct Read {
    pub set: Set,
    /// The place in the asset's stream of each vertex of each piece.
    own: Vec<Vec<u32>>,
}

/// One level of a model at rest. A skinned piece stands where it was bound.
pub fn read(model: &Imported, level: usize) -> Result<Read> {
    ensure!(level < count(model), "the model has {} levels, numbered from 0, which is the finest", count(model));
    let rig = &model.model.rig;
    let mut pose = Pose::default();
    rig.sample(&model.stream.keys, None, 0., false, &mut pose);
    let correction = model.model.correction.as_ref().map_or(Mat4::IDENTITY, Mat4::from_cols_array);
    let place = |m: Mat4| DAffine3::from_mat4(DMat4::from_cols_array(&m.to_cols_array().map(f64::from)));
    let mut out = Read { set: Set::default(), own: vec![] };
    let mut known: HashMap<(Option<usize>, Option<usize>), usize> = HashMap::new();
    let (stream, list) = pieces(model, level);
    for (k, (piece, (own, triangles))) in model.model.pieces.iter().zip(list).enumerate() {
        out.set.materials.push(piece.material_name.clone().unwrap_or_else(|| "default".into()));
        let mut mesh = mesh(stream, &own, piece.skin.is_some());
        mesh.materials = vec![k as u32; triangles.len()];
        mesh.triangles = triangles;
        // All joints agree at rest, unless the asset rests in another pose than
        // the one it was bound in.
        let at = match piece.skin {
            Some(s) => mesh.joints.first().map_or(Mat4::IDENTITY, |j| pose.joints[pose.starts[s] + j[0] as usize]),
            None => piece.node.map_or(Mat4::IDENTITY, |n| pose.world[n]),
        };
        if let Some(s) = piece.skin {
            // Numbers of nodes, which mean the same in every piece.
            let nodes: Vec<u16> = rig.skins[s].joints.iter().map(|&j| j as u16).collect();
            mesh.joints.iter_mut().flatten().for_each(|j| *j = nodes[*j as usize]);
        }
        match known.get(&(piece.node, piece.skin)) {
            Some(&i) => {
                out.set.pieces[i].mesh.append(&mesh);
                out.own[i].extend(own);
            }
            None => {
                known.insert((piece.node, piece.skin), out.own.len());
                let name = piece.node.and_then(|n| rig.nodes.get(n)).map_or_else(String::new, |n| n.name.clone());
                out.set.pieces.push(Piece { name, place: place(correction * at), mesh });
                out.own.push(own);
            }
        }
    }
    if !rig.skins.is_empty() {
        let bone = |(i, n): (usize, &art::visual::Node)| Joint { name: n.name.clone(), parent: n.parent, head: place(correction * pose.world[i]).translation };
        out.set.joints = rig.nodes.iter().enumerate().map(bone).collect();
    }
    Ok(out)
}

fn mesh(stream: &Stream, own: &[u32], skinned: bool) -> Mesh {
    let list: Vec<&ModelVertex> = own.iter().map(|&v| &stream.vertices[v as usize]).collect();
    let small = |x: i8| f32::from(x) / 127.;
    let mut out = Mesh {
        positions: list.iter().map(|v| Vec3::from_array(v.pos)).collect(),
        normals: list.iter().map(|v| Vec3::new(small(v.normal[0]), small(v.normal[1]), small(v.normal[2])).normalize_or(Vec3::Y)).collect(),
        tangents: list.iter().map(|v| tangent::decode(v.tangent).map_or(Vec4::ZERO, |(t, w)| t.extend(w))).collect(),
        ..Mesh::default()
    };
    if list.iter().any(|v| v.uv != [0.; 2]) {
        out.uvs.push(UvSet { name: "uv".into(), at: list.iter().map(|v| Vec2::from_array(v.uv)).collect() });
    }
    if list.iter().any(|v| v.color != [255; 4]) {
        out.colors = list.iter().map(|v| v.color.map(|c| f32::from(c) / 255.)).collect();
    }
    if skinned {
        out.joints = list.iter().map(|v| v.joints).collect();
        out.weights = list.iter().map(|v| v.weights.map(|w| f32::from(w) / 255.)).collect();
    }
    out
}

/// A level that was made from the finest one, piece by piece as the importer
/// takes them. What the kernel does not know, such as how a leaf bends in the
/// wind, comes from the vertex that each one is nearest to.
/// `from` names the vertex of the finest level for each one. `new` are the
/// pieces whose texture coordinates or colours are not from there, and the
/// sheet of each. `gone` says which pieces something else stands for.
pub fn write(model: &Imported, read: &Read, low: &Set, from: &[Vec<u32>], new: &BTreeMap<u32, Option<usize>>, gone: &[bool]) -> Vec<Option<Low>> {
    let stream = levels::finest(model).0;
    let mut out: Vec<Option<Low>> = model.model.pieces.iter().map(|_| None).collect();
    for ((piece, from), own) in low.pieces.iter().zip(from).zip(&read.own) {
        let mut materials = piece.mesh.materials.clone();
        materials.sort_unstable();
        materials.dedup();
        for k in materials {
            let part = &model.model.pieces[k as usize];
            // Strands only show from near, over cards that have their levels.
            if part.tress == Some(art::visual::Tress::Strands) {
                continue;
            }
            let joints: HashMap<u16, u16> = part.skin.map_or_else(HashMap::new, |s| model.model.rig.skins[s].joints.iter().zip(0..).map(|(&j, i)| (j as u16, i)).collect());
            let mut mesh = piece.mesh.clone();
            let mut keep = mesh.materials.iter().map(|m| *m == k);
            mesh.triangles.retain(|_| keep.next() == Some(true));
            mesh.materials.clear();
            let from: Vec<u32> = mesh.compact().iter().map(|&v| own[from[v as usize] as usize]).collect();
            let vertices = from.iter().enumerate().map(|(i, &old)| vertex(&mesh, i, &stream.vertices[old as usize], &joints, new.get(&k).copied())).collect();
            out[k as usize] = Some(Low { vertices, indices: mesh.triangles.into_flattened(), from, sheet: new.get(&k).copied().flatten(), ..Low::default() });
        }
    }
    // A piece that is gone has to say so, or the importer's own coarse one
    // stays. A piece cannot be empty, so it keeps a triangle without a size.
    for (k, ((low, part), old)) in out.iter_mut().zip(&model.model.pieces).zip(levels::finest(model).1).enumerate() {
        let coat = gone.get(k) == Some(&true) || part.material_name.as_deref().is_some_and(crate::kernel::glb::is_coat);
        if let (None, true, Some(&v)) = (&low, coat, old.first()) {
            *low = Some(Low { vertices: vec![stream.vertices[v as usize]], indices: vec![0; 3], from: vec![v], ..Low::default() });
        }
    }
    out
}

fn vertex(mesh: &Mesh, i: usize, old: &ModelVertex, joints: &HashMap<u16, u16>, new: Option<Option<usize>>) -> ModelVertex {
    let mut out = *old;
    if new.is_none() && mesh.positions[i].distance(Vec3::from_array(old.pos)) < 1e-6 * (1. + mesh.positions[i].length()) {
        return out;
    }
    out.pos = mesh.positions[i].to_array();
    let n = mesh.normals[i].to_array().map(|x| (x * 127.).round() as i8);
    out.normal = [n[0], n[1], n[2], old.normal[3]];
    if let Some(uv) = mesh.uvs.first() {
        out.uv = uv.at[i].to_array();
    }
    if let Some(t) = mesh.tangents.get(i) {
        out.tangent = tangent::encode(t.truncate(), t.w);
    }
    if new.flatten().is_some() {
        // The colour is in the sheet.
        out.color = [255; 4];
    } else if let Some(c) = mesh.colors.get(i) {
        out.color = c.map(|x| (x * 255.).round() as u8);
    }
    if let Some(w) = mesh.weights.get(i) {
        let mut bytes = w.map(|x| (x * 255.).round() as i32);
        // They must add up to 255, and the largest takes what rounding left.
        let most = (0..4).fold(0, |a, b| if bytes[b] > bytes[a] { b } else { a });
        bytes[most] += 255 - bytes.iter().sum::<i32>();
        out.weights = bytes.map(|x| x as u8);
        out.joints = [0, 1, 2, 3].map(|k| if bytes[k] > 0 { joints.get(&mesh.joints[i][k]).copied().unwrap_or(0) } else { 0 });
    }
    out
}
