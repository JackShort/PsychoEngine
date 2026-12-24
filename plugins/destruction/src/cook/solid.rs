//! Closed convex shells with per-corner shading attributes, in metres.
use super::*;
use geometry::{add, cross, dot, scale, sub};
use world::budgets::SAFE_MAX_COUNT;

#[derive(Clone, Copy, Debug)]
pub struct Corner {
    pub p: V,
    pub uv: [f64; 2],
    pub normal: V,
}
#[derive(Clone, Debug)]
pub struct Face {
    pub ring: Vec<Corner>,
    pub material: String,
    // Identity survives repeated clipping. Sign keeps the two halves distinct.
    pub source: Option<usize>,
    pub section: i32,
}
pub type Shell = Vec<Face>;
#[derive(Clone, Debug)]
pub struct Properties {
    pub volume: f64,
    pub centre: V,
    pub vertices: Vec<V>,
    // Clipping planes are stored with an original/cut bit. An intact
    // aggregate needs the exterior planes even before its first separation.
    pub planes: Vec<(V, f64, bool)>,
    pub size: V,
    // Full symmetric tensor about the centre, divided by mass.
    pub inertia: [V; 3],
}
pub fn norm(v: V) -> f64 {
    dot(v, v).sqrt()
}
pub fn unit(v: V) -> Result<V> {
    let length = norm(v);
    require(
        length.is_finite() && length > 1e-14,
        "A direction or triangle is degenerate",
    )?;
    Ok(scale(v, 1. / length))
}
pub fn basis(n: V) -> Result<(V, V)> {
    let seed = if n[0].abs() < 0.83 {
        [1., 0., 0.]
    } else {
        [0., 1., 0.]
    };
    let u = unit(cross(seed, n))?;
    Ok((u, cross(n, u)))
}
pub fn flat(p: V, normal: V, axes: (V, V), repeat: f64) -> Corner {
    Corner {
        p,
        normal,
        uv: [dot(p, axes.0) * repeat, dot(p, axes.1) * repeat],
    }
}
pub fn area(r: &[Corner]) -> V {
    let p = r[0].p;
    let mut value = ZERO;
    for i in 1..r.len() - 1 {
        value = add(value, cross(sub(r[i].p, p), sub(r[i + 1].p, p)));
    }
    scale(value, 0.5)
}
pub fn centroid(r: &[Corner]) -> V {
    let p = r[0].p;
    let (mut x, mut s) = (ZERO, 0.);
    for i in 1..r.len() - 1 {
        let (a, b) = (sub(r[i].p, p), sub(r[i + 1].p, p));
        let w = norm(cross(a, b));
        s += w;
        x = add(x, scale(add(a, b), w));
    }
    add(p, scale(x, 1. / (3. * s)))
}
pub fn bounds(points: impl Iterator<Item = V>) -> (V, V) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in points {
        for j in 0..3 {
            lo[j] = lo[j].min(p[j]);
            hi[j] = hi[j].max(p[j]);
        }
    }
    (lo, hi)
}

pub fn inspect(shell: &Shell, eps: f64, check_convexity: bool) -> Result<Properties> {
    require(
        (4..=SAFE_MAX_COUNT).contains(&shell.len()),
        "Expected a closed solid with at least 4 faces",
    )?;
    // Welding only identifies common edges. Per-side normals and UVs remain independent.
    let mut vertices: Vec<V> = Vec::new();
    let mut weld: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let mut edges: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut planes = Vec::new();
    let origin = shell[0].ring[0].p;
    for (index, face) in shell.iter().enumerate() {
        let r = &face.ring;
        require(r.len() >= 3, "A clipped face lost its boundary")?;
        let av = area(r);
        if norm(av) <= eps * eps * 8. {
            return Err(format!("Face {index} has zero area"));
        }
        let n = unit(av)?;
        planes.push((r[0].p, n));
        let mut indices = Vec::with_capacity(r.len());
        for corner in r {
            let p = corner.p;
            let key = sub(p, origin).map(|v| (v / eps).round() as i64);
            let id = if let Some(i) = weld.get(&key) {
                *i
            } else {
                // Independent cuts can land on opposite sides of a rounding threshold.
                let candidates =
                    weld.range([key[0] - 1, i64::MIN, i64::MIN]..=[key[0] + 1, i64::MAX, i64::MAX]);
                let near = candidates
                    .filter(|(k, _)| (k[1] - key[1]).abs() <= 1 && (k[2] - key[2]).abs() <= 1)
                    .map(|(_, v)| *v)
                    .find(|i| norm(sub(vertices[*i], p)) <= eps);
                let i = near.unwrap_or_else(|| {
                    vertices.push(p);
                    vertices.len() - 1
                });
                weld.insert(key, i);
                i
            };
            indices.push(id);
        }
        for k in 0..r.len() {
            let pair = (indices[k], indices[(k + 1) % r.len()]);
            if pair.0 == pair.1 {
                return Err(format!("Face {index} has a collapsed edge"));
            }
            if let Some(other) = edges.insert(pair, index) {
                return Err(format!(
                    "Faces {other} and {index} repeat a directed edge. Check winding and manifoldness"
                ));
            }
        }
    }
    for (&(a, b), f) in &edges {
        if !edges.contains_key(&(b, a)) {
            return Err(format!(
                "Open boundary at face {f}, edge {a} to {b}. Supply a closed solid"
            ));
        }
    }
    require(
        vertices.len() + shell.len() == 2 + edges.len() / 2,
        "Disconnected shell, handle or non-manifold vertex. Cook regions separately",
    )?;
    if check_convexity {
        // models.mesh supplies f32 fitted rest positions. Independent skin
        // sums on two triangles of one flat quad can differ by a fraction
        // of an ulp at mesh scale. This tolerance only tests supporting
        // planes, never vertex welding, cut geometry or the volume integral.
        let (lo, hi) = bounds(vertices.iter().copied());
        let support_tolerance = (4. * eps).max(norm(sub(hi, lo)) * f32::EPSILON as f64);
        for (index, (a, n)) in planes.iter().enumerate() {
            if vertices
                .iter()
                .any(|p| dot(*n, sub(*p, *a)) > support_tolerance)
            {
                return Err(format!(
                    "Face {index} is inward or concave. Supply outward convex faces or use the geometry library"
                ));
            }
        }
    }
    // Integrate tetrahedra about a local origin. This keeps second moments
    // accurate even for thin solids placed far from world zero.
    let mut volume = 0.;
    let mut first = ZERO;
    let mut second = [[0.; 3]; 3];
    for face in shell {
        let r = &face.ring;
        let a = sub(r[0].p, origin);
        for k in 1..r.len() - 1 {
            let (b, c) = (sub(r[k].p, origin), sub(r[k + 1].p, origin));
            let w = dot(a, cross(b, c)) / 6.;
            let s = add(a, add(b, c));
            volume += w;
            first = add(first, scale(s, w / 4.));
            for i in 0..3 {
                for j in 0..3 {
                    second[i][j] +=
                        w * (s[i] * s[j] + a[i] * a[j] + b[i] * b[j] + c[i] * c[j]) / 20.;
                }
            }
        }
    }
    require(
        volume > 1e-12 && volume.is_finite(),
        "Invalid or negligible signed volume",
    )?;
    let g = scale(first, 1. / volume);
    let centre = add(g, origin);
    let mut trace = 0.;
    for i in 0..3 {
        for j in 0..3 {
            second[i][j] = g[i] * g[j] - second[i][j] / volume;
        }
        trace -= second[i][i];
    }
    for (i, row) in second.iter_mut().enumerate() {
        row[i] += trace;
    }
    let (lo, hi) = bounds(vertices.iter().copied());
    let size = sub(hi, lo);
    Ok(Properties {
        volume,
        centre,
        vertices,
        planes: planes
            .into_iter()
            .zip(shell)
            .map(|((x, n), f)| (n, dot(x, n), f.section == 0))
            .collect(),
        size,
        inertia: second,
    })
}

pub fn read(mesh: &Value, repeat: f64) -> Result<(Shell, f64)> {
    check_keys(
        mesh,
        &["positions", "indices", "uv", "normals", "materials"],
        "mesh",
    )?;
    let points = array(&mesh["positions"], "mesh.positions", 4, SAFE_MAX_COUNT)?
        .iter()
        .map(|x| vector(x, "position", -10000., 10000.))
        .collect::<Result<Vec<_>>>()?;
    let (lo, hi) = bounds(points.iter().copied());
    let span = norm(sub(hi, lo));
    require(
        (0.002..=2000.).contains(&span),
        "Check the mesh scale in metres",
    )?;
    let eps = span * 1e-9;
    let indices = array(&mesh["indices"], "mesh.indices", 12, SAFE_MAX_COUNT)?;
    require(
        indices.len() % 3 == 0,
        "Index stream must contain complete triangles",
    )?;
    let uv = mesh
        .get("uv")
        .map(|x| array(x, "uv", points.len(), points.len()))
        .transpose()?;
    let normals = mesh
        .get("normals")
        .map(|x| array(x, "normals", points.len(), points.len()))
        .transpose()?;
    let materials = mesh
        .get("materials")
        .map(|x| array(x, "materials", indices.len() / 3, indices.len() / 3))
        .transpose()?;
    let mut faces = Vec::new();
    let mut used = BTreeSet::new();
    for (source, triangle) in indices.chunks_exact(3).enumerate() {
        let mut ids = [0usize; 3];
        for k in 0..3 {
            let index = triangle[k]
                .as_u64()
                .filter(|&x| x < points.len() as u64)
                .ok_or_else(|| format!("Face {source} has an invalid vertex index"))?
                as usize;
            used.insert(index);
            ids[k] = index;
        }
        let [a, b, c] = ids.map(|i| points[i]);
        let n = unit(cross(sub(b, a), sub(c, a)))
            .map_err(|_| format!("Face {source} has zero area"))?;
        let axes = basis(n)?;
        let mut ring = Vec::new();
        for index in ids {
            let mut v = flat(points[index], n, axes, repeat);
            if let Some(list) = normals {
                v.normal = unit(vector(&list[index], "normal", -10000., 10000.)?)?;
                if dot(n, v.normal) < -1e-5 {
                    return Err(format!(
                        "Vertex {index} normal points inward at face {source}"
                    ));
                }
            }
            if let Some(list) = uv {
                let xy = array(&list[index], "uv", 2, 2)?;
                v.uv = [
                    number(&xy[0], "u", -100000., 100000.)?,
                    number(&xy[1], "v", -100000., 100000.)?,
                ];
            }
            ring.push(v);
        }
        let material = materials
            .map(|xs| id(&xs[source], "surface slot"))
            .transpose()?
            .unwrap_or_else(|| "outside".into());
        faces.push(Face {
            ring,
            material,
            source: Some(source),
            section: 0,
        });
    }
    require(used.len() == points.len(), "Remove unreferenced vertices")?;
    Ok((faces, eps))
}

// Fixture geometry is original project geometry, with no external inputs.
pub fn stone() -> Value {
    json!({"positions":[[-0.93,-0.54,-0.35],[0.93,-0.54,-0.35],[0.82,0.54,-0.35],[-0.82,0.54,-0.35],
               [-0.93,-0.54,0.35],[0.93,-0.54,0.35],[0.82,0.54,0.35],[-0.82,0.54,0.35]],
        "indices":[0,2,1,0,3,2,4,5,6,4,6,7,0,1,5,0,5,4,1,2,6,1,6,5,2,3,7,2,7,6,3,0,4,3,4,7]})
}
