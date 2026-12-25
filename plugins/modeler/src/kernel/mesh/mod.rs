//! Triangles with everything a game keeps on them, in one type for a recipe's
//! model, an imported asset and buffers that a script made. Levels of detail,
//! comparisons and baking all work on it.
//!
//! A vertex is one position with one value of everything else, the way a
//! graphics card reads it. Where a value jumps across an edge, the edge has
//! two vertices at each end. So a UV seam, a hard edge and the end of a colour
//! need no list of their own: [`Mesh::topology`] finds them.
//!
//! Metres, Y up, counter-clockwise from outside. V runs down the image. A
//! tangent follows +U, and its fourth number turns `cross(normal, tangent)`
//! up the image.
mod convert;
mod frame;
mod raw;
mod snap;
#[cfg(test)]
pub(in crate::kernel) mod tests;
mod topology;

pub use convert::solid;
pub use frame::Edges;
pub use raw::Raw;
pub use topology::{Edge, Topology};

use crate::kernel::{
    fault::{Fault, Result},
    solid::{Bounds, MAX_COORDINATE, MAX_TRIANGLES},
};
use glam::{DAffine3, DMat3, DVec3, Vec2, Vec3, Vec4};

/// What the player holds in memory for one vertex.
pub const VERTEX_BYTES: usize = 44;
/// More influences than this never reach the graphics card.
pub const INFLUENCES: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UvSet {
    pub name: String,
    /// One for each vertex.
    pub at: Vec<Vec2>,
}

/// Every list is empty or has one entry for each vertex, except `triangles`
/// and `materials`, which count triangles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<Vec3>,
    /// Unit length.
    pub normals: Vec<Vec3>,
    pub tangents: Vec<Vec4>,
    /// The first set is the one that textures use.
    pub uvs: Vec<UvSet>,
    pub colors: Vec<[f32; 4]>,
    pub joints: Vec<[u16; INFLUENCES]>,
    /// Each four sum to one.
    pub weights: Vec<[f32; INFLUENCES]>,
    pub triangles: Vec<[u32; 3]>,
    /// Empty where everything has material zero.
    pub materials: Vec<u32>,
}

/// One mesh of a model and where it rests. A skinned one is already in model
/// space, so its place is the identity.
#[derive(Clone, Debug, Default)]
pub struct Piece {
    pub name: String,
    pub place: DAffine3,
    pub mesh: Mesh,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Joint {
    pub name: String,
    /// Comes before this one in the list.
    pub parent: Option<usize>,
    /// In model space.
    pub head: DVec3,
}
/// All meshes of a model.
#[derive(Clone, Debug, Default)]
pub struct Set {
    pub pieces: Vec<Piece>,
    pub materials: Vec<String>,
    pub joints: Vec<Joint>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }
    pub fn material(&self, triangle: usize) -> u32 {
        self.materials.get(triangle).copied().unwrap_or(0)
    }
    pub fn corners(&self, triangle: usize) -> [DVec3; 3] {
        self.triangles[triangle].map(|i| self.positions[i as usize].as_dvec3())
    }
    /// Twice the area along the normal.
    pub fn cross(&self, triangle: usize) -> DVec3 {
        let [a, b, c] = self.corners(triangle);
        (b - a).cross(c - a)
    }
    pub fn area(&self) -> f64 {
        (0..self.triangles.len()).map(|t| self.cross(t).length() / 2.).sum()
    }
    /// Only means something for a closed surface.
    pub fn volume(&self) -> f64 {
        (0..self.triangles.len())
            .map(|t| {
                let [a, b, c] = self.corners(t);
                a.dot(b.cross(c)) / 6.
            })
            .sum()
    }
    /// Of the vertices that triangles use.
    pub fn bounds(&self) -> Option<Bounds> {
        Bounds::of(self.triangles.iter().flatten().map(|&i| self.positions[i as usize].as_dvec3()))
    }
    /// What the player keeps in memory for it.
    pub fn bytes(&self) -> usize {
        self.positions.len() * VERTEX_BYTES + self.triangles.len() * 12
    }
    pub fn uv(&self, name: &str) -> Option<&UvSet> {
        self.uvs.iter().find(|u| u.name == name)
    }

    /// Refuse lists that do not belong together, and numbers nothing can draw.
    pub fn check(&self) -> Result<()> {
        let n = self.positions.len();
        let lists = [
            ("normals", self.normals.len()),
            ("tangents", self.tangents.len()),
            ("colors", self.colors.len()),
            ("joints", self.joints.len()),
            ("weights", self.weights.len()),
        ];
        let uvs = self.uvs.iter().map(|u| (u.name.as_str(), u.at.len()));
        if let Some((name, have)) = lists.into_iter().chain(uvs).find(|&(_, have)| have != 0 && have != n) {
            return Err(Fault::new("mesh_lists", format!("`{name}` has {have} entries for {n} vertices.")).fix("give one entry for each vertex"));
        }
        if self.joints.len() != self.weights.len() {
            return Err(Fault::new("mesh_lists", "`joints` and `weights` only work together.").fix("give both, or neither"));
        }
        if !self.materials.is_empty() && self.materials.len() != self.triangles.len() {
            return Err(Fault::new("mesh_lists", format!("`materials` has {} entries for {} triangles.", self.materials.len(), self.triangles.len()))
                .fix("give one material number for each triangle"));
        }
        if self.triangles.len() > MAX_TRIANGLES {
            return Err(Fault::new("mesh_too_large", format!("The mesh has {} triangles. The limit is {MAX_TRIANGLES}.", self.triangles.len())).fix("split it into several meshes"));
        }
        for (t, tri) in self.triangles.iter().enumerate() {
            if let Some(bad) = tri.iter().find(|&&i| i as usize >= n) {
                return Err(Fault::new("mesh_index", format!("Triangle {t} uses vertex {bad}, but there are {n}, numbered from 0.")).fix("count vertices from 0"));
            }
        }
        if let Some(i) = self.positions.iter().position(|p| !p.is_finite() || p.abs().max_element() as f64 > MAX_COORDINATE) {
            return Err(Fault::new("mesh_position", format!("Vertex {i} is at {}. Every number must be finite and within {MAX_COORDINATE} metres.", self.positions[i]))
                .fix("give positions in metres around the origin"));
        }
        Ok(())
    }

    /// Drop vertices that no triangle uses. `keep` hears the old number of
    /// each vertex that stays, in the new order.
    pub fn compact(&mut self) -> Vec<u32> {
        let mut new = vec![u32::MAX; self.positions.len()];
        let mut old = vec![];
        for i in self.triangles.iter_mut().flatten() {
            let to = &mut new[*i as usize];
            if *to == u32::MAX {
                *to = old.len() as u32;
                old.push(*i);
            }
            *i = *to;
        }
        self.pick(&old);
        old
    }
    /// Keep these vertices, in this order. The triangles are the caller's.
    pub(in crate::kernel) fn pick(&mut self, old: &[u32]) {
        fn take<T: Copy>(list: &mut Vec<T>, old: &[u32]) {
            if !list.is_empty() {
                *list = old.iter().map(|&i| list[i as usize]).collect();
            }
        }
        take(&mut self.positions, old);
        take(&mut self.normals, old);
        take(&mut self.tangents, old);
        self.uvs.iter_mut().for_each(|u| take(&mut u.at, old));
        take(&mut self.colors, old);
        take(&mut self.joints, old);
        take(&mut self.weights, old);
    }
    /// One vertex where several are equal in everything.
    pub fn weld(&mut self) {
        let bits = |x: f32| (x + 0.).to_bits();
        let mut seen = std::collections::HashMap::new();
        let mut old: Vec<u32> = vec![];
        let to: Vec<u32> = (0..self.positions.len())
            .map(|i| {
                let mut key: Vec<u32> = Vec::with_capacity(24);
                key.extend(self.positions[i].to_array().map(bits));
                self.normals.get(i).iter().for_each(|v| key.extend(v.to_array().map(bits)));
                self.tangents.get(i).iter().for_each(|v| key.extend(v.to_array().map(bits)));
                self.uvs.iter().filter_map(|u| u.at.get(i)).for_each(|v| key.extend(v.to_array().map(bits)));
                self.colors.get(i).iter().for_each(|v| key.extend(v.map(bits)));
                self.joints.get(i).iter().for_each(|v| key.extend(v.map(u32::from)));
                self.weights.get(i).iter().for_each(|v| key.extend(v.map(bits)));
                *seen.entry(key).or_insert_with(|| {
                    old.push(i as u32);
                    old.len() as u32 - 1
                })
            })
            .collect();
        self.triangles.iter_mut().flatten().for_each(|i| *i = to[*i as usize]);
        self.pick(&old);
    }

    /// Moved to another place. A mirror turns the triangles over, so that
    /// they still face out.
    pub fn moved(&self, place: &DAffine3) -> Self {
        let mut out = self.clone();
        if *place == DAffine3::IDENTITY {
            return out;
        }
        let m = place.matrix3;
        let flip = m.determinant() < 0.;
        let turn = if m.determinant().abs() > 1e-18 { m.inverse().transpose() } else { DMat3::IDENTITY };
        out.positions.iter_mut().for_each(|p| *p = place.transform_point3(p.as_dvec3()).as_vec3());
        let sign = if flip { -1. } else { 1. };
        out.normals.iter_mut().for_each(|n| *n = (turn * n.as_dvec3()).normalize_or(DVec3::Y).as_vec3());
        out.tangents.iter_mut().for_each(|t| *t = (m * t.truncate().as_dvec3()).normalize_or_zero().as_vec3().extend(t.w * sign));
        if flip {
            out.triangles.iter_mut().for_each(|t| t.swap(1, 2));
        }
        out
    }

    /// Add another mesh. A list that only one of them has is filled up.
    pub fn append(&mut self, other: &Self) {
        fn join<T: Copy>(a: &mut Vec<T>, b: &[T], (na, nb): (usize, usize), fill: T) {
            if a.is_empty() && b.is_empty() {
                return;
            }
            a.resize(na, fill);
            a.extend(b);
            a.resize(na + nb, fill);
        }
        let n = (self.positions.len(), other.positions.len());
        join(&mut self.normals, &other.normals, n, Vec3::Y);
        join(&mut self.tangents, &other.tangents, n, Vec4::ZERO);
        join(&mut self.colors, &other.colors, n, [1.; 4]);
        join(&mut self.joints, &other.joints, n, [0; 4]);
        join(&mut self.weights, &other.weights, n, [1., 0., 0., 0.]);
        for u in &other.uvs {
            if self.uv(&u.name).is_none() {
                self.uvs.push(UvSet { name: u.name.clone(), at: vec![] });
            }
        }
        for u in &mut self.uvs {
            // A set that is there has a place for every vertex, also of a mesh
            // that had none before.
            u.at.resize(n.0, Vec2::ZERO);
            u.at.extend(other.uv(&u.name).map_or(&[][..], |o| &o.at));
            u.at.resize(n.0 + n.1, Vec2::ZERO);
        }
        let t = (self.triangles.len(), other.triangles.len());
        join(&mut self.materials, &other.materials, t, 0);
        self.positions.extend(&other.positions);
        self.triangles.extend(other.triangles.iter().map(|t| t.map(|i| i + n.0 as u32)));
    }
}

impl Set {
    /// Everything in one mesh, at rest in model space. Small gaps that rounding
    /// left in a piece are closed.
    pub fn whole(&self) -> Mesh {
        let mut out = Mesh::default();
        self.pieces.iter().for_each(|p| out.append(&p.mesh.moved(&p.place).snapped()));
        out
    }
    pub fn triangles(&self) -> usize {
        self.pieces.iter().map(|p| p.mesh.triangles.len()).sum()
    }
    pub fn vertices(&self) -> usize {
        self.pieces.iter().map(|p| p.mesh.positions.len()).sum()
    }
    pub fn bytes(&self) -> usize {
        self.pieces.iter().map(|p| p.mesh.bytes()).sum()
    }
}
