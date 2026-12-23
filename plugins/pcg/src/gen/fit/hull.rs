//! Deterministic conflict-list hull. Input order never determines the seed
//! simplex or horizon order. All plane tests run in double precision.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug)]
pub(super) struct Hull {
    pub vertices: Vec<DVec3>,
    pub triangles: Vec<[u16; 3]>,
    pub volume: f64,
    pub padded: bool,
}

fn compare(a: &DVec3, b: &DVec3) -> std::cmp::Ordering {
    a.x.total_cmp(&b.x)
        .then(a.y.total_cmp(&b.y))
        .then(a.z.total_cmp(&b.z))
}

#[derive(Debug)]
struct Face {
    indices: [usize; 3],
    origin: DVec3,
    normal: DVec3,
    outside: Vec<usize>,
}
impl Face {
    fn new(points: &[DVec3], inside: DVec3, mut indices: [usize; 3]) -> Result<Self> {
        let [a, b, c] = indices.map(|i| points[i]);
        let mut n = (b - a)
            .cross(c - a)
            .try_normalize()
            .ok_or("Collinear hull horizon")?;
        if (inside - a).dot(n) > 0. {
            indices.swap(0, 1);
            n = -n;
        }
        Ok(Self {
            indices,
            origin: a,
            normal: n,
            outside: vec![],
        })
    }
    fn gap(&self, p: DVec3) -> f64 {
        (p - self.origin).dot(self.normal)
    }
}

fn farthest(points: &[DVec3], score: impl Fn(DVec3) -> f64) -> usize {
    (0..points.len())
        .max_by(|&i, &j| score(points[i]).total_cmp(&score(points[j])))
        .unwrap()
}

fn assign(
    points: &[DVec3],
    candidates: impl Iterator<Item = usize>,
    faces: &mut [Face],
    eps: f64,
    budget: &mut Budget,
) -> Result<()> {
    let mut used = 0;
    for i in candidates {
        for face in faces.iter_mut() {
            used += 1;
            if face.gap(points[i]) > eps {
                face.outside.push(i);
                break;
            }
        }
    }
    budget.take(used)
}

fn assemble(points: &[DVec3], faces: Vec<Face>, inside: DVec3, padded: bool) -> Result<Hull> {
    let mut remap = BTreeMap::new();
    for f in &faces {
        for i in f.indices {
            remap.insert(i, 0u16);
        }
    }
    if faces.len() > 4096 || remap.len() > 4096 {
        return Err(
            "Hull exceeds the collision mesh budget. Use a lower LOD or a primitive".into(),
        );
    }
    let mut vertices = Vec::with_capacity(remap.len());
    for (&i, index) in &mut remap {
        *index = vertices.len() as u16;
        vertices.push(points[i]);
    }
    let mut triangles = vec![];
    let mut volume = 0.;
    let mut edges = BTreeMap::new();
    for f in &faces {
        let tri = f.indices.map(|i| remap[&i]);
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if edges.remove(&(b, a)).is_none() && edges.insert((a, b), ()).is_some() {
                return Err("Non-manifold hull edge".into());
            }
        }
        let [a, b, c] = f.indices.map(|i| points[i] - inside);
        volume += a.dot(b.cross(c)) / 6.;
        triangles.push(tri);
    }
    if !edges.is_empty()
        || volume <= 0.
        || !volume.is_finite()
        || triangles.len() + 4 != 2 * vertices.len()
    {
        return Err("Hull failed the closed solid check".into());
    }
    Ok(Hull {
        vertices,
        triangles,
        volume,
        padded,
    })
}

pub(super) fn build(mut p: Vec<DVec3>, thickness: f64, budget: &mut Budget) -> Result<Hull> {
    p.sort_unstable_by(compare);
    p.dedup();
    if p.len() < 3 {
        return Err("At least three distinct points are required for a hull".into());
    }
    budget.take(p.len())?;
    let a = 0;
    let b = farthest(&p, |v| v.distance_squared(p[a]));
    let edge = (p[b] - p[a]).normalize();
    let c = farthest(&p, |v| (v - p[a]).cross(edge).length_squared());
    let n = (p[c] - p[a])
        .cross(edge)
        .try_normalize()
        .ok_or("A convex hull needs non-collinear points")?;
    let d = farthest(&p, |v| (v - p[a]).dot(n).abs());
    let eps = 1e-10 * (p[b] - p[a]).length().max(1.);
    // A rigid transform rounded to f32 need not keep a flat sheet exactly
    // coplanar. Bound the rounding error in world space and project the two
    // caps together, preserving coverage of every original point.
    let scale = p.iter().map(|v| v.abs().max_element()).fold(1f64, f64::max);
    let plane_error = (4. * f64::from(f32::EPSILON) * scale).min(thickness * 0.49);
    let padded = (p[d] - p[a]).dot(n).abs() <= eps.max(plane_error);
    let d = if padded {
        // Give flat sheets an explicit small thickness, centered on the source.
        // Re-use the regular closed hull and manifold checks on the extrusion.
        let offset = n * (0.5 * thickness);
        let anchor = p[a];
        let first = p.len();
        p.reserve(first);
        for i in 0..first {
            let projected = p[i] - n * (p[i] - anchor).dot(n);
            p.push(projected + offset);
            p[i] = projected - offset;
        }
        first
    } else {
        d
    };
    let inside = (p[a] + p[b] + p[c] + p[d]) * 0.25;
    let mut faces = [[a, b, c], [b, c, d], [a, c, d], [a, b, d]]
        .map(|tri| Face::new(&p, inside, tri))
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    assign(
        &p,
        (0..p.len()).filter(|i| ![a, b, c, d].contains(i)),
        &mut faces,
        eps,
        budget,
    )?;
    let mut displaced = vec![];
    let mut horizon = BTreeMap::new();
    while let Some(face) = faces.iter().find(|f| !f.outside.is_empty()) {
        budget.take(faces.len() + face.outside.len())?;
        let eye = *face
            .outside
            .iter()
            .max_by(|&&i, &&j| face.gap(p[i]).total_cmp(&face.gap(p[j])))
            .unwrap();
        faces.retain_mut(|f| {
            if f.gap(p[eye]) <= eps {
                return true;
            }
            displaced.append(&mut f.outside);
            for k in 0..3 {
                let (x, y) = (f.indices[k], f.indices[(k + 1) % 3]);
                if horizon.remove(&(y, x)).is_none() {
                    horizon.insert((x, y), ());
                }
            }
            false
        });
        if horizon.len() < 3 {
            return Err("Degenerate convex hull horizon".into());
        }
        let keep = faces.len();
        for &(x, y) in horizon.keys() {
            faces.push(Face::new(&p, inside, [x, y, eye])?)
        }
        horizon.clear();
        if faces.len() > 4096 {
            return Err("Hull exceeds 4096 faces. Use a lower LOD or primitive".into());
        }
        assign(
            &p,
            displaced.drain(..).filter(|&v| v != eye),
            &mut faces[keep..],
            eps,
            budget,
        )?;
    }
    assemble(&p, faces, inside, padded)
}
