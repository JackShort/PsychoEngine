//! From a solid to primitives: shaded corners, split by material and merged
//! where position, normal, UV and weights all agree.
use super::{file::File, material::Paint};
use crate::kernel::{
    fault::{Fault, Result},
    finish::Coat,
    model::{Model, Part},
    organic, shade,
};
use blake3::Hasher;
use glam::{DAffine3, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

pub type Uvs<'a> = Option<&'a [[[f32; 2]; 3]]>;
pub type Weights<'a> = Option<&'a [[(u16, f32); 4]]>;

#[derive(Default)]
pub struct Primitive {
    /// None is the neutral material for parts that name none.
    pub material: Option<u32>,
    /// Zero, or which of the repeating images it shows, and after those which
    /// material of a coat, counted from one.
    pub coat: u16,
    /// Linear, 65535 for one.
    pub(super) tints: Vec<[u16; 4]>,
    pub(super) positions: Vec<f32>,
    pub(super) normals: Vec<f32>,
    pub(super) uvs: Vec<f32>,
    /// From root to tip, on hair only.
    pub(super) flow: Vec<f32>,
    pub(super) joints: Vec<[u16; 4]>,
    pub(super) weights: Vec<[u8; 4]>,
    pub(super) indices: Vec<u32>,
}

/// Equal keys make equal meshes.
pub fn key(model: &Model, i: usize, uvs: Uvs, weights: Weights, coat: Option<&Coat>, worn: bool) -> [u8; 32] {
    let part = &model.parts[i];
    let s = &part.solid;
    let mut h = Hasher::new_derive_key("modeler export mesh");
    let mut words: Vec<u8> = Vec::with_capacity(s.points.len() * 24 + s.triangles.len() * 16);
    let count = |n: usize| (n as u64).to_le_bytes();
    h.update(&count(s.points.len()));
    h.update(&count(s.triangles.len()));
    h.update(&count(uvs.map_or(0, <[_]>::len)));
    h.update(&count(weights.map_or(0, <[_]>::len)));
    s.points.iter().for_each(|p| p.to_array().iter().for_each(|x| words.extend(x.to_bits().to_le_bytes())));
    s.triangles.iter().flatten().chain(&s.owner).for_each(|x| words.extend(x.to_le_bytes()));
    for x in &s.surfaces {
        words.push(x.kind as u8);
        words.extend(x.material.or(part.material).unwrap_or(u32::MAX).to_le_bytes());
    }
    uvs.iter().copied().flatten().flatten().flatten().for_each(|x| words.extend(x.to_bits().to_le_bytes()));
    for (j, w) in weights.iter().copied().flatten().flatten() {
        words.extend(j.to_le_bytes());
        words.extend(w.to_bits().to_le_bytes());
    }
    if let Some(c) = coat {
        c.of.iter().for_each(|k| words.extend(k.to_le_bytes()));
        words.extend(c.tint.as_flattened().as_flattened());
    }
    if weights.is_some() || worn {
        // Skinned points are stored where the part rests, and no two coats are
        // alike.
        words.extend((i as u64).to_le_bytes());
    }
    h.update(&words);
    *h.finalize().as_bytes()
}

pub fn build(part: &Part, place: &DAffine3, uvs: Uvs, weights: Weights, coat: Option<&Coat>, hair: &dyn Fn(u32) -> bool) -> Result<Vec<Primitive>> {
    let solid = &part.solid;
    if uvs.is_some_and(|u| u.len() != solid.triangles.len()) || weights.is_some_and(|w| w.len() != solid.points.len()) || coat.is_some_and(|c| c.of.len() != solid.triangles.len()) {
        return Err(Fault::new("export_mismatch", "The UVs or skin weights do not belong to this solid."));
    }
    let shaded = shade::shade(solid);
    let haired = |s: &crate::kernel::Surface| s.material.or(part.material).is_some_and(hair);
    let flow = if solid.surfaces.iter().any(haired) { organic::flow(solid) } else { None };
    let weights: Option<Vec<([u16; 4], [u8; 4])>> = weights.map(|w| w.iter().map(quantize).collect());
    type Corner = ([u32; 3], [u32; 3], [u32; 2], ([u16; 4], [u8; 4]), [u8; 3]);
    type Group = (Primitive, HashMap<Corner, u32>);
    let mut groups: BTreeMap<(Option<u32>, u16), Group> = BTreeMap::new();
    for (t, corners) in shaded.triangles.iter().enumerate() {
        let surface = &solid.surfaces[solid.owner[t] as usize];
        let (out, seen) = groups.entry((surface.material.or(part.material), coat.map_or(0, |c| c.of[t]))).or_default();
        let tint = coat.filter(|c| c.of[t] > 0).map(|c| c.tint[t]);
        for (k, &c) in corners.iter().enumerate() {
            // Adding zero turns -0 into 0, which would otherwise split points.
            let p = place.transform_point3(shaded.positions[c as usize]).as_vec3() + Vec3::ZERO;
            let n = shaded.normals[c as usize].as_vec3().normalize_or(Vec3::Y) + Vec3::ZERO;
            let uv = uvs.map(|u| u[t][k]);
            let skin = weights.as_ref().map(|w| w[shaded.point[c as usize] as usize]).unwrap_or_default();
            let bits = |v: Vec3| v.to_array().map(f32::to_bits);
            let key = (bits(p), bits(n), uv.unwrap_or_default().map(|x| (x + 0.).to_bits()), skin, tint.map_or([255; 3], |c| c[k]));
            let next = seen.len() as u32;
            let index = *seen.entry(key).or_insert_with(|| {
                out.positions.extend(p.to_array());
                out.normals.extend(n.to_array());
                out.uvs.extend(uv.iter().flatten());
                if let Some(f) = flow.as_ref().filter(|_| haired(surface)) {
                    out.flow.extend(place.transform_vector3(f[shaded.point[c as usize] as usize]).as_vec3().to_array());
                }
                if let Some([r, g, b]) = tint.map(|c| c[k]) {
                    out.tints.push([r, g, b, 255].map(|x| u16::from(x) * 257));
                }
                if weights.is_some() {
                    out.joints.push(skin.0);
                    out.weights.push(skin.1);
                }
                next
            });
            out.indices.push(index);
        }
        // Points may meet once they are rounded to 32 bits.
        let n = out.indices.len();
        let [a, b, c] = [out.indices[n - 3], out.indices[n - 2], out.indices[n - 1]];
        let at = |i: u32| &out.positions[i as usize * 3..i as usize * 3 + 3];
        if at(a) == at(b) || at(b) == at(c) || at(c) == at(a) {
            out.indices.truncate(n - 3);
        }
    }
    let primitives = groups.into_iter().filter(|(_, (p, _))| !p.indices.is_empty());
    Ok(primitives.map(|((material, coat), (p, _))| Primitive { material, coat, ..p }).collect())
}

/// Weights as bytes that sum to exactly 255, the largest taking the rest.
pub(super) fn quantize(w: &[(u16, f32); 4]) -> ([u16; 4], [u8; 4]) {
    let sum: f32 = w.iter().map(|x| x.1.max(0.)).sum();
    if sum <= 0. {
        return ([w[0].0, 0, 0, 0], [255, 0, 0, 0]);
    }
    let mut out = w.map(|(_, x)| (x.max(0.) / sum * 255.).round() as i32);
    let most = (0..4).fold(0, |a, b| if out[b] > out[a] { b } else { a });
    out[most] += 255 - out.iter().sum::<i32>();
    // Unused slots must name joint zero.
    let joint = |k: usize| if out[k] > 0 { w[k].0 } else { 0 };
    ([0, 1, 2, 3].map(joint), out.map(|x| x as u8))
}

/// The same corners as one mesh. Repeating images count as materials after
/// the model's own, and `plain` is the number for parts that name none.
pub fn gather(primitives: Vec<Primitive>, repeats: u32, plain: u32) -> crate::kernel::mesh::Mesh {
    use crate::kernel::mesh::{Mesh, UvSet};
    let mut out = Mesh::default();
    for p in primitives {
        let material = if p.coat > 0 { repeats + u32::from(p.coat) - 1 } else { p.material.unwrap_or(plain) };
        let triple = |v: &[f32]| v.chunks_exact(3).map(Vec3::from_slice).collect::<Vec<_>>();
        let mesh = Mesh {
            positions: triple(&p.positions),
            normals: triple(&p.normals),
            uvs: if p.uvs.is_empty() { vec![] } else { vec![UvSet { name: "uv".into(), at: p.uvs.chunks_exact(2).map(glam::Vec2::from_slice).collect() }] },
            colors: p.tints.iter().map(|c| c.map(|x| f32::from(x) / 65535.)).collect(),
            joints: p.joints,
            weights: p.weights.iter().map(|w| w.map(|x| f32::from(x) / 255.)).collect(),
            materials: vec![material; p.indices.len() / 3],
            triangles: p.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect(),
            ..Mesh::default()
        };
        out.append(&mesh);
    }
    out
}

/// A mesh as `gather` made it, material by material. `repeats` has the material
/// that each repeating image belongs to, none for a coat, and `count` the
/// model's own.
pub fn primitives(mesh: &crate::kernel::mesh::Mesh, count: u32, repeats: &[Option<u32>]) -> Vec<Primitive> {
    let mut all: Vec<u32> = (0..mesh.triangles.len()).map(|t| mesh.material(t)).collect();
    let of = all.clone();
    all.sort_unstable();
    all.dedup();
    let coat = |m: u32| m.checked_sub(count).map(|k| k as usize).filter(|&k| k < repeats.len());
    let part = |m: u32| {
        let mut own = mesh.clone();
        own.triangles = mesh.triangles.iter().zip(&of).filter(|x| *x.1 == m).map(|x| *x.0).collect();
        own.materials.clear();
        own.compact();
        let skin: Vec<([u16; 4], [u8; 4])> = own.joints.iter().zip(&own.weights).map(|(j, w)| quantize(&[0, 1, 2, 3].map(|k| (j[k], w[k])))).collect();
        Primitive {
            material: if m < count { Some(m) } else { coat(m).and_then(|k| repeats[k]) },
            coat: coat(m).map_or(0, |k| k as u16 + 1),
            tints: own.colors.iter().map(|c| c.map(|x| (x * 65535.).round() as u16)).collect(),
            positions: own.positions.iter().flat_map(|p| p.to_array()).collect(),
            normals: own.normals.iter().flat_map(|n| n.to_array()).collect(),
            uvs: own.uvs.first().map_or_else(Vec::new, |u| u.at.iter().flat_map(|p| p.to_array()).collect()),
            flow: vec![],
            joints: skin.iter().map(|s| s.0).collect(),
            weights: skin.iter().map(|s| s.1).collect(),
            indices: own.triangles.into_flattened(),
        }
    };
    all.into_iter().map(part).collect()
}

pub fn emit(out: &mut File, name: &str, primitives: Vec<Primitive>, paint: &mut Paint) -> Result<u32> {
    let list: Vec<Value> = primitives
        .into_iter()
        .map(|p| {
            let mut attributes = json!({
                "POSITION": out.vertices(&p.positions, "VEC3", true),
                "NORMAL": out.vertices(&p.normals, "VEC3", false),
            });
            if !p.uvs.is_empty() {
                attributes["TEXCOORD_0"] = json!(out.vertices(&p.uvs, "VEC2", false));
            }
            if !p.flow.is_empty() {
                attributes["_FLOW"] = json!(out.vertices(&p.flow, "VEC3", false));
            }
            if !p.tints.is_empty() {
                attributes["COLOR_0"] = json!(out.tints(&p.tints));
            }
            if !p.joints.is_empty() {
                attributes["JOINTS_0"] = json!(out.joints(&p.joints));
                attributes["WEIGHTS_0"] = json!(out.weights(&p.weights));
            }
            let indices = out.indices(&p.indices);
            Ok(json!({"attributes": attributes, "indices": indices, "material": paint.index(p.material, p.coat)?}))
        })
        .collect::<Result<_>>()?;
    out.meshes.push(json!({"name": name, "primitives": list}));
    Ok(out.meshes.len() as u32 - 1)
}
