//! Normals and tangents for a mesh that came without them.
use super::Mesh;
use crate::kernel::fault::{Fault, Result};
use glam::{DVec2, DVec3, Vec3};
use std::collections::{HashMap, HashSet};

/// Which edges light breaks at.
#[derive(Clone, Debug)]
pub enum Edges {
    /// Every edge that turns by more than this, in radians.
    Turn(f64),
    /// These pairs of points and no others.
    Listed(HashSet<[u32; 2]>),
}

impl Mesh {
    /// Make normals, and split vertices where an edge is hard. The normal of
    /// a corner is the sum of the triangles that it reaches around its point
    /// without crossing a hard edge, each weighted by its angle there.
    pub fn make_normals(&mut self, edges: &Edges) {
        let top = self.topology();
        let faces: Vec<DVec3> = (0..self.triangles.len()).map(|t| self.cross(t).normalize_or_zero()).collect();
        // Corners that share a normal, joined across each smooth edge.
        let mut root: Vec<u32> = (0..self.triangles.len() as u32 * 3).collect();
        fn find(root: &mut [u32], mut i: u32) -> u32 {
            while root[i as usize] != i {
                root[i as usize] = root[root[i as usize] as usize];
                i = root[i as usize];
            }
            i
        }
        let corner = |t: u32, p: u32| {
            let k = self.triangles[t as usize].iter().position(|&i| top.point[i as usize] == p).unwrap_or(0);
            t * 3 + k as u32
        };
        for e in top.edges.iter().filter(|e| !e.open && !e.tangled) {
            let [a, b] = e.faces;
            let smooth = match edges {
                Edges::Turn(most) => faces[a as usize].angle_between(faces[b as usize]) <= *most,
                Edges::Listed(list) => !list.contains(&e.ends),
            };
            if smooth {
                for p in e.ends {
                    let (x, y) = (find(&mut root, corner(a, p)), find(&mut root, corner(b, p)));
                    root[x.max(y) as usize] = x.min(y);
                }
            }
        }
        let mut sums = vec![DVec3::ZERO; root.len()];
        for (t, face) in faces.iter().enumerate() {
            let c = self.corners(t);
            for k in 0..3 {
                let angle = angle(c[k], c[(k + 1) % 3], c[(k + 2) % 3]);
                sums[find(&mut root, (t * 3 + k) as u32) as usize] += *face * angle;
            }
        }
        let mut made: HashMap<(u32, u32), u32> = HashMap::new();
        let mut old = vec![];
        let mut normals: Vec<Vec3> = vec![];
        let mut triangles = self.triangles.clone();
        for (t, tri) in triangles.iter_mut().enumerate() {
            for (k, i) in tri.iter_mut().enumerate() {
                let group = find(&mut root, (t * 3 + k) as u32);
                *i = *made.entry((*i, group)).or_insert_with(|| {
                    old.push(*i);
                    normals.push(sums[group as usize].normalize_or(faces[t]).normalize_or(DVec3::Y).as_vec3());
                    old.len() as u32 - 1
                });
            }
        }
        self.pick(&old);
        self.tangents.clear();
        self.normals = normals;
        self.triangles = triangles;
    }

    /// Make tangents along +U of the first UV set. Every triangle adds its
    /// own direction, weighted by its angle, and mirrored sides sum apart,
    /// which is what the player does. A vertex without a direction gets zero.
    pub fn make_tangents(&mut self) -> Result<()> {
        let Some(uv) = self.uvs.first() else {
            return Err(Fault::new("mesh_no_uvs", "Tangents follow the texture, and this mesh has no UVs.").fix("add a UV set first"));
        };
        let mut corners = HashMap::new();
        let bits = |x: f32| (x + 0.).to_bits();
        let of: Vec<usize> = (0..self.positions.len())
            .map(|i| {
                let key = (self.positions[i].to_array().map(bits), self.normals[i].to_array().map(bits), uv.at[i].to_array().map(bits));
                let next = corners.len();
                *corners.entry(key).or_insert(next)
            })
            .collect();
        let mut sums = vec![[(DVec3::ZERO, 0.); 2]; corners.len()];
        for (t, tri) in self.triangles.iter().enumerate() {
            let p = self.corners(t);
            let w: [DVec2; 3] = tri.map(|i| uv.at[i as usize].as_dvec2());
            let (e1, e2, d1, d2) = (p[1] - p[0], p[2] - p[0], w[1] - w[0], w[2] - w[0]);
            let r = d1.perp_dot(d2);
            if r.abs() < 1e-20 {
                continue;
            }
            let (along_u, along_v) = ((e1 * d2.y - e2 * d1.y) / r, (e2 * d1.x - e1 * d2.x) / r);
            for k in 0..3 {
                let n = self.normals[tri[k] as usize].as_dvec3();
                let t = (along_u - n * along_u.dot(n)).normalize_or_zero();
                let angle = angle(p[k], p[(k + 1) % 3], p[(k + 2) % 3]);
                let side = usize::from(n.cross(t).dot(along_v) < 0.);
                let sum = &mut sums[of[tri[k] as usize]][side];
                sum.0 += t * angle;
                sum.1 += angle;
            }
        }
        self.tangents = of
            .iter()
            .zip(&self.normals)
            .map(|(&c, n)| {
                let side = usize::from(sums[c][1].1 > sums[c][0].1);
                let (n, sum) = (n.as_dvec3(), sums[c][side].0);
                let t = (sum - n * sum.dot(n)).normalize_or_zero();
                t.as_vec3().extend(if t == DVec3::ZERO { 0. } else if side == 0 { -1. } else { 1. })
            })
            .collect();
        Ok(())
    }
}

fn angle(at: DVec3, a: DVec3, b: DVec3) -> f64 {
    let (a, b) = (a - at, b - at);
    a.cross(b).length().atan2(a.dot(b))
}
