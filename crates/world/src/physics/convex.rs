//! Closed, oriented convex solids. Authoring triangulation is validated as a
//! connected sphere, then internal face diagonals are removed for the solver.
//! Prepared data lives with a static definition, never the mutable tick state.
use super::*;
mod compound;
mod inertia;
pub use compound::{CompoundProperties, PartProperties};
pub(super) use compound::MAX_PARTS;
use inertia::Integral;
pub use inertia::{ConvexProperties, MassFrame};

#[derive(Debug)]
pub(super) struct Hull {
    pub points: Vec<V>,
    pub faces: Vec<Face>,
    pub edges: Vec<Edge>,
    pub triangles: Vec<[usize; 3]>,
    integral: Integral,
    /// Empty for a leaf. An aggregate root only has volume moments and children.
    members: Vec<Hull>,
    neighbors: Vec<(usize, f64)>,
    /// A cylinder or cone in local space. Its points and triangles are
    /// an equal-volume stand-in for wet-volume integrals, never contacts.
    curve: Option<curved::Frustum>,
}

#[derive(Debug)]
pub(super) struct Face {
    /// Vertex indices in outward right-hand winding.
    pub ring: Vec<usize>,
    pub normal: V,
}

#[derive(Debug, Copy, Clone)]
pub(super) struct Edge {
    /// Each adjacent triangle contributes one vertex across this edge. Their
    /// projections suffice to reject axes outside the edge's normal cone.
    pub a: usize,
    pub b: usize,
    pub across: [usize; 2],
}

#[derive(Clone, Copy)]
struct Half {
    face: usize,
    across: usize,
    forward: bool,
}

pub(super) fn prepare(shape: &Shape) -> Result<Option<Box<Hull>>> {
    match shape {
        Shape::Convex {
            vertices,
            triangles,
        } => Hull::new(vertices, triangles).map(|v| Some(Box::new(v))),
        Shape::Compound { parts } => Hull::compound(parts).map(|(group, _)| Some(Box::new(group))),
        Shape::Cylinder { .. } | Shape::Cone { .. } => {
            curved::check(shape).map(|f| Some(Box::new(Hull::revolved(f))))
        }
        _ => Ok(None),
    }
}

impl Hull {
    pub(super) fn new(vertices: &[[f32; 3]], raw: &[[u16; 3]]) -> Result<Self> {
        let count = vertices.len();
        if !(4..=256).contains(&count)
            || !(4..=508).contains(&raw.len())
            || !vertices.iter().all(|p| bounded(*p, 10_000.))
        {
            return Err(
                "Convex requires 4–256 finite local vertices (±10000 m) and 4–508 triangles".into(),
            );
        }
        // Match checkpoint normalization before building the cached topology.
        let points: Vec<V> = vertices.iter().map(|p| vec(p.map(zero))).collect();
        let mean = points.iter().copied().sum::<V>() / (count as f64);
        let radius = points.iter().map(|p| p.distance(mean)).fold(0f64, f64::max);
        // A few f32 ulps in local shape scale allow a rotated planar quad
        // supplied as two triangles. Shape coordinates remain untouched.
        let tol = (radius * 7e-7).max(1e-10);
        for (i, p) in points.iter().enumerate() {
            if points[..i].iter().any(|q| q.distance_squared(*p) <= 1e-18) {
                return Err(format!("Convex vertex {i} is duplicated"));
            }
        }
        let mut halves: BTreeMap<(usize, usize), Vec<Half>> = BTreeMap::new();
        let mut normals = Vec::with_capacity(raw.len());
        let mut used = vec![false; count];
        let mut triangles = Vec::with_capacity(raw.len());
        for (face, indices) in raw.iter().enumerate() {
            let tri = indices.map(usize::from);
            if tri.iter().any(|&i| i >= count) {
                return Err(format!("Convex triangle {face} index outside vertices"));
            }
            let [a, b, c] = tri.map(|i| points[i]);
            let area = (b - a).cross(c - a);
            if area.length_squared() < 1e-24 {
                return Err(format!("Convex triangle {face} is degenerate"));
            }
            let n = area.normalize();
            if (a - mean).dot(n) <= tol * 0.05 {
                return Err(format!(
                    "Convex triangle {face} must wind outward around a solid interior"
                ));
            }
            if points.iter().any(|p| (*p - a).dot(n) > tol) {
                return Err(format!(
                    "Convex triangle {face} has vertices outside its supporting plane"
                ));
            }
            for k in 0..3 {
                let (i, j) = (tri[k], tri[(k + 1) % 3]);
                used[i] = true;
                let sides = halves.entry((i.min(j), i.max(j))).or_default();
                if sides.len() >= 2 || sides.first().is_some_and(|s| s.forward == (i < j)) {
                    return Err(format!(
                        "Convex edge {i}–{j} is non-manifold or inconsistently wound"
                    ));
                }
                sides.push(Half {
                    face,
                    across: tri[(k + 2) % 3],
                    forward: i < j,
                });
            }
            normals.push(n);
            triangles.push(tri);
        }
        if used.contains(&false) {
            return Err("Convex contains an unused vertex".into());
        }
        if halves.values().any(|s| s.len() != 2) || raw.len() != 2 * count - 4 {
            return Err(
                "Convex must be a closed triangulated surface with two faces per edge".into(),
            );
        }
        let mut links = vec![Vec::new(); raw.len()];
        for sides in halves.values() {
            let (i, j) = (sides[0].face, sides[1].face);
            links[i].push(j);
            links[j].push(i);
        }
        let mut seen = vec![false; raw.len()];
        let mut todo = vec![0usize];
        while let Some(i) = todo.pop() {
            if !seen[i] {
                seen[i] = true;
                todo.extend_from_slice(&links[i]);
            }
        }
        if seen.contains(&false) {
            return Err("Convex must be one connected surface".into());
        }

        // Flood only through adjacent triangles sharing a plane. Comparing
        // every candidate to the original plane avoids chaining a bevel.
        let mut owners = vec![usize::MAX; raw.len()];
        let mut faces = Vec::new();
        for (i, &normal) in normals.iter().enumerate() {
            if owners[i] != usize::MAX {
                continue;
            }
            let face = faces.len();
            let anchor = points[triangles[i][0]];
            faces.push(Face {
                normal,
                ring: vec![],
            });
            owners[i] = face;
            todo.push(i);
            while let Some(j) = todo.pop() {
                for &k in &links[j] {
                    if owners[k] == usize::MAX
                        && normals[k].distance_squared(normal) < 1e-11
                        && triangles[k]
                            .iter()
                            .all(|&v| (points[v] - anchor).dot(normal).abs() <= tol)
                    {
                        owners[k] = face;
                        todo.push(k);
                    }
                }
            }
        }
        let mut edges = Vec::new();
        let mut next = vec![BTreeMap::<usize, usize>::new(); faces.len()];
        for (&(a, b), sides) in &halves {
            let (i, j) = (owners[sides[0].face], owners[sides[1].face]);
            if i == j {
                continue;
            }
            edges.push(Edge {
                a,
                b,
                across: [sides[0].across, sides[1].across],
            });
            let (u, v) = if sides[0].forward { (a, b) } else { (b, a) };
            if next[i].insert(u, v).is_some() || next[j].insert(v, u).is_some() {
                return Err("Convex face has a branching boundary".into());
            }
        }
        for (face, mut map) in faces.iter_mut().zip(next) {
            let Some(&start) = map.keys().next() else {
                return Err("Convex face has no boundary".into());
            };
            let mut v = start;
            while let Some(dest) = map.remove(&v) {
                face.ring.push(v);
                v = dest;
            }
            if v != start || !map.is_empty() || face.ring.len() < 3 {
                return Err("Convex face must have one continuous boundary".into());
            }
        }
        let integral = Integral::new(mean, &points, &triangles);
        if !integral.volume.is_finite() || integral.volume <= 1e-15 {
            return Err("Convex volume must be positive (above 1e-15 m³)".into());
        }
        Ok(Self {
            points,
            faces,
            edges,
            triangles,
            integral,
            members: Vec::new(),
            neighbors: Vec::new(),
            curve: None,
        })
    }
    pub(super) fn revolved(f: curved::Frustum) -> Self {
        let (points, triangles) = f.proxy();
        Self {
            points,
            faces: vec![],
            edges: vec![],
            triangles,
            integral: Integral::revolved(f),
            members: Vec::new(),
            neighbors: Vec::new(),
            curve: Some(f),
        }
    }
    pub(super) fn curve(&self) -> Option<curved::Frustum> {
        self.curve
    }
    pub(super) fn frame(&self, mass: f32, center: [f32; 3]) -> (V, Option<[f32; 4]>) {
        self.integral.frame(mass, vec(center))
    }
}

#[cfg(test)]
mod tests;
