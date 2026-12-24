//! Meshes that did not come from a recipe, as a file for the importer.
use super::{
    file::{File, numbers},
    material::Paint,
    mesh,
};
use crate::kernel::{
    doc::Material,
    fault::{Fault, Result},
    glb::Dressing,
    mesh::Set,
    model::Model,
};
use glam::{DMat4, DVec3};
use serde_json::json;

/// One node for each piece, with its materials, its first set of UVs, its
/// colours and its skin. `materials` are found by their name, and one that is
/// not there is plain.
pub fn write_set(set: &Set, materials: &[Material], name: &str) -> Result<Vec<u8>> {
    if set.triangles() == 0 {
        return Err(Fault::new("mesh_empty", "There are no triangles.").fix("{ positions: [0, 0, 0, 1, 0, 0, 0, 1, 0], triangles: [0, 1, 2] }"));
    }
    let of = |n: &String| materials.iter().find(|m| m.name == *n).cloned().unwrap_or_else(|| Material { name: n.clone(), ..Material::default() });
    let model = Model { materials: set.materials.iter().map(of).collect(), ..Model::default() };
    let dressing = Dressing::default();
    let (mut out, mut paint) = (File::default(), Paint::new(&model, &dressing));
    let mut roots = vec![];
    for p in &set.pieces {
        p.mesh.check()?;
        let skinned = !p.mesh.weights.is_empty() && !set.joints.is_empty();
        // A skin ignores where its node stands.
        let mut own = if skinned { p.mesh.moved(&p.place) } else { p.mesh.clone() };
        if !skinned {
            own.joints.clear();
            own.weights.clear();
        }
        if own.triangles.is_empty() {
            continue;
        }
        let mut node = json!({"name": p.name, "mesh": mesh::emit(&mut out, &p.name, mesh::primitives(&own, model.materials.len() as u32, &[]), &mut paint)?});
        if skinned {
            node["skin"] = json!(0);
        } else if p.place != Default::default() {
            node["matrix"] = numbers(DMat4::from(p.place).to_cols_array());
        }
        roots.push(out.nodes.len());
        out.nodes.push(node);
    }
    if out.nodes.iter().any(|n| !n["skin"].is_null()) {
        let first = out.nodes.len();
        for (i, j) in set.joints.iter().enumerate() {
            let above = j.parent.map_or(DVec3::ZERO, |p| set.joints[p].head);
            let mut node = json!({"name": j.name, "translation": numbers((j.head - above).to_array())});
            let children: Vec<usize> = (0..set.joints.len()).filter(|&c| set.joints[c].parent == Some(i)).map(|c| c + first).collect();
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            if j.parent.is_none() {
                roots.push(first + i);
            }
            out.nodes.push(node);
        }
        let inverse: Vec<f32> = set.joints.iter().flat_map(|j| DMat4::from_translation(-j.head).to_cols_array()).map(|x| x as f32).collect();
        let inverse = out.floats(&inverse, "MAT4", false);
        out.skins.push(json!({"joints": (first..first + set.joints.len()).collect::<Vec<_>>(), "inverseBindMatrices": inverse}));
    }
    paint.finish(&mut out)?;
    out.finish(&roots, name, json!({}))
}
