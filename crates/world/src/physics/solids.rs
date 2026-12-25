//! A static mesh that consists of many solids, like a building of its walls and floors. Each solid
//! brings the tree over its own faces, so a body that loses some of them needs only a new list.
use super::*;
use std::sync::Arc;

/// One solid of a mesh: corners in the space of the body, and faces. It never changes, and all
/// bodies that contain it can share it.
#[derive(Debug)]
pub struct Solid {
    pub(super) vertices: Vec<[f32; 3]>,
    pub(super) triangles: Vec<[u16; 3]>,
    pub(super) tree: mesh::MeshTree,
}
/// The solids of a body, each with the number that hits report as its section, in rising order.
pub type Solids = Vec<(u16, Arc<Solid>)>;

impl Solid {
    /// Corners that no face has are left out.
    pub fn new(vertices: &[[f32; 3]], triangles: &[[u16; 3]]) -> Result<Self> {
        let mut number = vec![u16::MAX; vertices.len()];
        let (mut corners, mut faces) = (vec![], Vec::with_capacity(triangles.len()));
        for t in triangles {
            let mut face = [0; 3];
            for (&v, to) in t.iter().zip(&mut face) {
                let n = number.get_mut(usize::from(v)).ok_or("Mesh index outside vertices")?;
                if *n == u16::MAX {
                    *n = u16::try_from(corners.len()).map_err(|e| e.to_string())?;
                    corners.push(vertices[usize::from(v)].map(zero));
                }
                *to = *n;
            }
            faces.push(face);
        }
        Self::exact(corners, faces)
    }
    fn exact(vertices: Vec<[f32; 3]>, triangles: Vec<[u16; 3]>) -> Result<Self> {
        let shape = Shape::Mesh { vertices, triangles };
        shape.validate()?;
        let Shape::Mesh { vertices, triangles } = shape else { unreachable!() };
        let tree = mesh::MeshTree::new(&vertices, &triangles);
        Ok(Self { vertices, triangles, tree })
    }
    /// The same solid with every corner somewhere else. `before` comes back if that is what it is.
    pub fn moved(&self, to: impl Fn([f32; 3]) -> [f32; 3], before: Option<&Arc<Self>>) -> Result<Arc<Self>> {
        let vertices: Vec<_> = self.vertices.iter().map(|&v| to(v).map(zero)).collect();
        match before.filter(|b| b.triangles == self.triangles && b.vertices == vertices) {
            Some(known) => Ok(known.clone()),
            None => Self::exact(vertices, self.triangles.clone()).map(Arc::new),
        }
    }
    pub fn corners(&self) -> usize {
        self.vertices.len()
    }
}

/// The body whose shape is all of these solids.
pub(super) fn fill(body: &mut Body, solids: &Solids) -> Result<()> {
    let (corners, faces) = solids.iter().fold((0, 0), |n, (_, s)| (n.0 + s.vertices.len(), n.1 + s.triangles.len()));
    if solids.is_empty() || corners > MAX_MESH_VERTICES || faces > MAX_MESH_TRIANGLES {
        return Err(format!("A body takes 1 to {MAX_MESH_VERTICES} corners and {MAX_MESH_TRIANGLES} faces, not {corners} and {faces}"));
    }
    if !solids.is_sorted_by(|a, b| a.0 < b.0) {
        return Err("The solids of a body need rising numbers".into());
    }
    let (mut vertices, mut triangles) = (Vec::with_capacity(corners), Vec::with_capacity(faces));
    let mut sections = Vec::with_capacity(faces);
    for (section, s) in solids {
        let first = vertices.len() as u16;
        vertices.extend_from_slice(&s.vertices);
        triangles.extend(s.triangles.iter().map(|t| t.map(|v| v + first)));
        sections.resize(triangles.len(), *section);
    }
    body.shape = Shape::Mesh { vertices, triangles };
    body.triangle_sections = sections;
    body.separate_sections = true;
    Ok(())
}
/// What `fill` made this body from.
pub(super) fn split(body: &Body) -> Result<Solids> {
    let bad = || "separateSections needs a mesh whose sections follow each other, each with its own vertices";
    let Shape::Mesh { vertices, triangles } = &body.shape else { return Err(bad().into()) };
    if triangles.is_empty() || body.triangle_sections.len() != triangles.len() {
        return Err(bad().into());
    }
    let (mut out, mut face, mut first) = (Solids::new(), 0, 0);
    for run in body.triangle_sections.chunk_by(|a, b| a == b) {
        let faces = &triangles[face..face + run.len()];
        let (lo, hi) = faces.iter().flatten().fold((usize::MAX, 0), |b, &v| (b.0.min(v.into()), b.1.max(usize::from(v))));
        if lo != first || hi >= vertices.len() || out.last().is_some_and(|(s, _)| *s >= run[0]) {
            return Err(bad().into());
        }
        let faces = faces.iter().map(|t| t.map(|v| v - first as u16)).collect();
        out.push((run[0], Arc::new(Solid::exact(vertices[first..=hi].to_vec(), faces)?)));
        (face, first) = (face + run.len(), hi + 1);
    }
    if first != vertices.len() { Err(bad().into()) } else { Ok(out) }
}
/// The numbers of the solids that only one of the two has, or that differ, with the bounds of each.
pub(super) fn difference(old: &Solids, new: &Solids) -> Vec<geometry::Bounds> {
    let (mut a, mut b, mut out) = (old.iter().peekable(), new.iter().peekable(), vec![]);
    loop {
        let (x, y) = (a.peek().map(|s| s.0), b.peek().map(|s| s.0));
        let (x, y) = match (x, y) {
            (None, None) => return out,
            (Some(p), Some(q)) => (a.next_if(|_| p <= q), b.next_if(|_| q <= p)),
            _ => (a.next(), b.next()),
        };
        match (x, y) {
            (Some((_, p)), Some((_, q))) if Arc::ptr_eq(p, q) || p.triangles == q.triangles && p.vertices == q.vertices => {}
            (Some((_, p)), Some((_, q))) => out.push(p.tree.bounds().union(q.tree.bounds())),
            (Some((_, s)), None) | (None, Some((_, s))) => out.push(s.tree.bounds()),
            (None, None) => unreachable!(),
        }
    }
}
