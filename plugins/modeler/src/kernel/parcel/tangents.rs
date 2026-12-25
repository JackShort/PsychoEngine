//! Tangents for the vertices of a file. Without them every program works out
//! its own, and a map of baked normals then bends the light a little
//! differently in each. These are the ones that the player makes.
use super::{Parcel, index};
use crate::kernel::{
    fault::Result,
    mesh::{Mesh, UvSet},
};
use glam::{Vec2, Vec3};
use serde_json::{Value, json};

impl Parcel {
    /// Tangents for each primitive that has none, and has UVs to follow.
    /// `all` is for any material, and without it only for those that read
    /// them: with a map of normals, or brushed. Answers with the vertices.
    pub fn add_tangents(&mut self, all: bool) -> Result<usize> {
        let reads = |m: &Value| !m["normalTexture"].is_null() || !m["extensions"]["KHR_materials_anisotropy"].is_null();
        let mut count = 0;
        for i in 0..self.list("meshes").len() {
            for k in 0..self.doc["meshes"][i]["primitives"].as_array().map_or(0, Vec::len) {
                let p = self.doc["meshes"][i]["primitives"][k].clone();
                let a = &p["attributes"];
                let material = index(&p["material"]).and_then(|m| self.list("materials").get(m));
                if !a["TANGENT"].is_null() || !(all || material.is_some_and(reads)) {
                    continue;
                }
                let (Some(at), Some(n), Some(uv), Some(triangles)) =
                    (self.table(&a["POSITION"]), self.table(&a["NORMAL"]), self.table(&a["TEXCOORD_0"]), self.triangles(&p))
                else {
                    continue;
                };
                let mut mesh = Mesh {
                    positions: at.rows().map(Vec3::from_array).collect(),
                    normals: n.rows().map(Vec3::from_array).collect(),
                    uvs: vec![UvSet { name: "uv".into(), at: uv.rows().map(Vec2::from_array).collect() }],
                    triangles,
                    ..Mesh::default()
                };
                mesh.make_tangents()?;
                let list: Vec<f32> = mesh
                    .tangents
                    .iter()
                    .zip(&mesh.normals)
                    // A place without a direction in the texture still needs a
                    // tangent, and any will do.
                    .flat_map(|(t, n)| if t.w == 0. { n.any_orthonormal_vector().extend(1.) } else { *t }.to_array())
                    .collect();
                count += mesh.tangents.len();
                let new = self.vertices(&list, "VEC4", 4);
                self.doc["meshes"][i]["primitives"][k]["attributes"]["TANGENT"] = json!(new);
            }
        }
        Ok(count)
    }
}
