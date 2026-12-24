//! Which triangles meet, and what changes where they do.
use super::Mesh;
use glam::Vec3;
use std::collections::HashMap;

/// Normals closer than this belong to one smooth surface. Stored normals have
/// steps of half a degree.
const SMOOTH: f32 = 0.9994; // 2 degrees

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    /// Points, the lower number first.
    pub ends: [u32; 2],
    /// The first two triangles at the edge. `u32::MAX` where there is none.
    pub faces: [u32; 2],
    /// Only one triangle.
    pub open: bool,
    /// More than two triangles, or two that face different ways.
    pub tangled: bool,
    /// The normal jumps.
    pub hard: bool,
    /// The texture coordinates of any set jump.
    pub seam: bool,
    /// The material changes.
    pub border: bool,
    /// The colour or the skin weights jump.
    pub step: bool,
}
impl Edge {
    /// Whether any value jumps here, so that the edge must stay a line.
    pub fn marked(&self) -> bool {
        self.open || self.tangled || self.hard || self.seam || self.border || self.step
    }
}

#[derive(Clone, Debug, Default)]
pub struct Topology {
    /// Different positions.
    pub points: Vec<Vec3>,
    /// The point of each vertex.
    pub point: Vec<u32>,
    /// In the order of the triangles that first use them.
    pub edges: Vec<Edge>,
}
impl Topology {
    /// Every edge has two triangles that face the same way.
    pub fn closed(&self) -> bool {
        !self.edges.is_empty() && self.edges.iter().all(|e| !e.open && !e.tangled)
    }
    pub fn open(&self) -> usize {
        self.edges.iter().filter(|e| e.open).count()
    }
}

impl Mesh {
    pub fn topology(&self) -> Topology {
        let mut out = Topology::default();
        let mut seen: HashMap<[u32; 3], u32> = HashMap::new();
        for p in &self.positions {
            let key = p.to_array().map(|x| (x + 0.).to_bits());
            let next = out.points.len() as u32;
            let i = *seen.entry(key).or_insert(next);
            if i == next {
                out.points.push(*p);
            }
            out.point.push(i);
        }
        // The edge and the vertices of its first triangle, along the edge.
        let mut at: HashMap<[u32; 2], (usize, [u32; 2])> = HashMap::new();
        for (t, tri) in self.triangles.iter().enumerate() {
            for k in 0..3 {
                let (i, j) = (tri[k], tri[(k + 1) % 3]);
                let (a, b) = (out.point[i as usize], out.point[j as usize]);
                if a == b {
                    continue;
                }
                let ((ends, own), ahead) = if a < b { (([a, b], [i, j]), true) } else { (([b, a], [j, i]), false) };
                match at.get(&ends) {
                    None => {
                        at.insert(ends, (out.edges.len(), own));
                        // `tangled` holds the direction until the second one comes.
                        out.edges.push(Edge { ends, faces: [t as u32, u32::MAX], open: true, tangled: ahead, hard: false, seam: false, border: false, step: false });
                    }
                    Some(&(e, first)) => {
                        let edge = &mut out.edges[e];
                        if edge.open {
                            edge.open = false;
                            edge.faces[1] = t as u32;
                            edge.tangled = edge.tangled == ahead;
                        } else {
                            edge.tangled = true;
                        }
                        edge.border |= self.material(edge.faces[0] as usize) != self.material(t);
                        for (&x, &y) in first.iter().zip(&own).filter(|(x, y)| x != y) {
                            let (x, y) = (x as usize, y as usize);
                            edge.hard |= !self.normals.is_empty() && self.normals[x].dot(self.normals[y]) < SMOOTH;
                            edge.seam |= self.uvs.iter().any(|u| u.at[x] != u.at[y]);
                            edge.step |= !self.colors.is_empty() && self.colors[x] != self.colors[y]
                                || !self.weights.is_empty() && self.influence(x) != self.influence(y);
                        }
                    }
                }
            }
        }
        for e in out.edges.iter_mut().filter(|e| e.open) {
            e.tangled = false;
        }
        out
    }
    /// The joints that move a vertex, in the order of their numbers.
    pub(super) fn influence(&self, i: usize) -> Vec<(u16, u32)> {
        let mut out: Vec<(u16, u32)> =
            self.joints[i].iter().zip(self.weights[i]).filter(|x| x.1 > 0.).map(|(&j, w)| (j, w.to_bits())).collect();
        out.sort_unstable();
        out
    }
}
