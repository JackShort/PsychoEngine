//! Exact boundary of a convex collection. A non-convex collection is never
//! silently filled across a missing section. Keep the conservative interior
//! fit or request a different set of prospective owners.
use super::*;
use geometry::{cross, dot, inverse, sub, turn};
use recipe::Part;
use solid::{basis, bounds, norm};

#[derive(Clone, Copy)]
struct Point {
    i: usize,
    x: f64,
    y: f64,
}
fn side(a: Point, b: Point, c: Point) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}
fn contour(points: &[V], n: V, b: f64, eps: f64) -> Result<Vec<usize>> {
    let (u, v) = basis(n)?;
    let mut flat = Vec::new();
    let origin = points[0];
    for (i, p) in points.iter().enumerate() {
        if (dot(*p, n) - b).abs() <= eps {
            let x = sub(*p, origin);
            flat.push(Point {
                i,
                x: dot(x, u),
                y: dot(x, v),
            });
        }
    }
    if flat.len() < 3 {
        return Ok(Vec::new());
    }
    flat.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let half = |seq: &[Point]| {
        let mut rim: Vec<Point> = vec![];
        for &p in seq {
            while rim.len() >= 2 {
                let a = rim[rim.len() - 2];
                let b = rim[rim.len() - 1];
                if side(a, b, p) > 0. {
                    break;
                }
                rim.pop();
            }
            rim.push(p);
        }
        rim.pop();
        rim
    };
    let mut edge = half(&flat);
    flat.reverse();
    edge.extend(half(&flat));
    // Remove near-collinear points from the complete *cyclic* rim. A point
    // half-way along a cut may be a few ulps outside a vertical edge and
    // become the first or last sorted point, where half-chain simplification
    // alone never reaches it. Keep exactly the same corners on adjacent faces.
    while edge.len() >= 3 {
        let len = edge.len();
        let collinear = (0..len).find(|&i| {
            let a = edge[(i + len - 1) % len];
            let b = edge[i];
            let c = edge[(i + 1) % len];
            let chord = ((c.x - a.x).powi(2) + (c.y - a.y).powi(2)).sqrt();
            side(a, b, c) <= eps * chord
        });
        if let Some(i) = collinear {
            edge.remove(i);
        } else {
            break;
        }
    }
    Ok(edge.into_iter().map(|v| v.i).collect())
}
// A flat face need not remain flat after encoding its local vertices as
// f32. A fan from an arbitrary corner can introduce a reflex edge on a thin
// sliver. Clip supporting ears of the *rounded* outer envelope. Every convex
// polygon triangulation has an ear. Prefer broad ears on coplanar ties and
// retain the initial cyclic order for equal scores across architectures.
const MAX_HULL_VERTICES: usize = 256;
const MAX_HULL_FACES: usize = 508;

fn triangulate(rim: &[usize], local: &[V], n: V, eps: f64) -> Result<Vec<[usize; 3]>> {
    require(rim.len() <= MAX_HULL_VERTICES, "Convex vertex budget exceeded")?;
    let mut left = rim.to_vec();
    let mut out = Vec::with_capacity(left.len() - 2);
    while left.len() > 3 {
        let count = left.len();
        let mut best = None;
        let mut score = (f64::INFINITY, 0.);
        for j in 0..count {
            let tri = [
                left[(j + count - 1) % count],
                left[j],
                left[(j + 1) % count],
            ];
            let [a, b, c] = tri.map(|i| local[i]);
            let v = cross(sub(b, a), sub(c, a));
            if dot(v, n) <= eps * eps {
                continue;
            }
            let area = norm(v);
            let gap = rim
                .iter()
                .map(|&i| dot(v, sub(local[i], a)))
                .fold(0., f64::max)
                / area;
            // Suppress roundoff in the f64 plane test only. Genuine
            // nonplanarity introduced by f32 controls diagonal selection.
            let error = if gap <= eps * 1e-6 { 0. } else { gap };
            if (error, -area) < score {
                best = Some((j, tri));
                score = (error, -area);
            }
        }
        let (j, tri) = best.ok_or("Face collapsed at physics precision")?;
        out.push(tri);
        left.remove(j);
    }
    out.push([left[0], left[1], left[2]]);
    Ok(out)
}

#[derive(Clone)]
pub struct Hull {
    pub vertices: Vec<V>,
    pub triangles: Vec<[usize; 3]>,
    pub ratio: f64,
    pub rings: Vec<(Vec<usize>, V)>,
    pub eps: f64,
}
impl Hull {
    // Quantization takes place in the owner's frame. The best supporting
    // diagonal can change when a leaf is attached to a larger assembly.
    pub fn rebase(&mut self, pivot: V) -> Result<()> {
        if self.rings.is_empty() {
            return Ok(());
        }
        let local = self
            .vertices
            .iter()
            .map(|p| sub(*p, pivot).map(|x| x as f32 as f64))
            .collect::<Vec<_>>();
        self.triangles.clear();
        for (rim, n) in &self.rings {
            self.triangles
                .extend(triangulate(rim, &local, *n, self.eps)?);
        }
        for tri in &self.triangles {
            let [a, b, c] = tri.map(|i| local[i]);
            let n = solid::unit(cross(sub(b, a), sub(c, a)))?;
            require(
                local.iter().all(|p| dot(n, sub(*p, a)) <= 2. * self.eps),
                "Part lost convexity in the owner's local frame",
            )?;
        }
        Ok(())
    }
    pub fn shape(&self, pivot: V, q: Q) -> Value {
        let inv = inverse(q);
        let local = self
            .vertices
            .iter()
            .map(|p| turn(inv, sub(*p, pivot)))
            .collect::<Vec<_>>();
        json!({"type":"convex","vertices":local,"triangles":self.triangles})
    }
}

pub fn exact(parts: &[Part], mask: &PartSet) -> Result<Hull> {
    let members = mask
        .iter()
        .map(|i| {
            parts[i]
                .solid
                .as_ref()
                .ok_or_else(|| "No solid".to_string())
        })
        .collect::<Result<Vec<_>>>()?;
    require(!members.is_empty(), "Empty convex set")?;
    let all = || members.iter().flat_map(|s| s.vertices.iter().copied());
    let (lo, hi) = bounds(all());
    let eps = norm(sub(hi, lo)) * (f32::EPSILON as f64);
    let mut packed = BTreeMap::new();
    for p in all() {
        let k = sub(p, lo).map(|d| (d / eps).round() as i64);
        packed.entry(k).or_insert(p);
    }
    let vertices: Vec<_> = packed.into_values().collect();
    let mut known: Vec<(V, f64)> = Vec::new();
    for &(n, b, _) in members.iter().flat_map(|v| v.planes.iter()) {
        if known
            .iter()
            .any(|(u, d)| dot(n, *u) > 1. - 1e-12 && (b - *d).abs() < eps)
        {
            continue;
        }
        if vertices.iter().any(|v| dot(n, *v) > b + eps) {
            continue;
        }
        known.push((n, b));
    }
    require(known.len() >= 4, "Concave or thin assembly")?;
    require(known.len() <= MAX_HULL_FACES, "More than 508 support faces")?;
    let mut mass = 0.;
    let mut pivot = ZERO;
    for p in mask.iter().map(|i| &parts[i]) {
        mass += p.mass;
        pivot = geometry::add(pivot, geometry::scale(p.centre, p.mass));
    }
    pivot = geometry::scale(pivot, 1. / mass);
    let quantized: Vec<_> = vertices
        .iter()
        .map(|v| sub(*v, pivot).map(|x| x as f32 as f64))
        .collect();
    let mut triangles = Vec::new();
    let mut rings = Vec::new();
    let mut points = Vec::new();
    let mut indices = BTreeMap::new();
    let mut edges = BTreeSet::new();
    let mut volume = 0.;
    for (n, b) in known {
        let rim = contour(&vertices, n, b, eps)?;
        require(rim.len() >= 3, "Unresolved supporting face")?;
        for triangle in triangulate(&rim, &quantized, n, eps)? {
            let [a, b, c] = triangle.map(|i| sub(vertices[i], lo));
            let av = cross(sub(b, a), sub(c, a));
            require(dot(av, n) > eps * eps, "Degenerate convex face")?;
            volume += dot(a, cross(b, c)) / 6.;
            let local = triangle.map(|i| {
                *indices.entry(i).or_insert_with(|| {
                    points.push(vertices[i]);
                    points.len() - 1
                })
            });
            for k in 0..3 {
                require(
                    edges.insert((local[k], local[(k + 1) % 3])),
                    "Duplicate oriented edge in convex hull",
                )?
            }
            triangles.push(local);
        }
        rings.push((rim.into_iter().map(|k| indices[&k]).collect(), n));
    }
    require(
        (4..=MAX_HULL_VERTICES).contains(&points.len()),
        "Convex vertex budget exceeded",
    )?;
    require(
        points.len() + triangles.len() == edges.len() / 2 + 2
            && edges.iter().all(|&(i, j)| edges.contains(&(j, i))),
        "Non-convex group has an open hull",
    )?;
    let size = members.iter().map(|m| m.volume).sum::<f64>();
    let ratio = volume / size;
    require(
        (ratio - 1.).abs() < 1e-6,
        "A convex envelope would bridge an opening",
    )?;
    // The engine uses f32 body-local support points. Check planarity and
    // convexity once more in that representation before claiming exactness.
    let local: Vec<_> = points
        .iter()
        .map(|v| sub(*v, pivot).map(|x| x as f32 as f64))
        .collect();
    let tolerance = eps * 2.;
    for tri in &triangles {
        let [a, b, c] = tri.map(|i| local[i]);
        let n = solid::unit(cross(sub(b, a), sub(c, a)))?;
        require(
            local.iter().all(|p| dot(n, sub(*p, a)) <= tolerance),
            "Convex support lost in f32. Simplify near-coplanar edges",
        )?;
    }
    Ok(Hull {
        vertices: points,
        triangles,
        ratio,
        rings,
        eps,
    })
}

pub struct Plan {
    policy: String,
    candidates: BTreeMap<PartSet, Result<compound::Candidate>>,
}
impl Plan {
    pub fn new(a: &recipe::Assembly, l: &graph::Layout, policy: &str) -> Result<Self> {
        require(
            matches!(policy, "innerBox" | "convex" | "auto" | "compound"),
            "Unknown collision policy",
        )?;
        let n = a.parts.len();
        let mut candidates = BTreeMap::new();
        let leaves = if policy == "compound" {
            Some(compound::leaves(&a.parts)?)
        } else {
            None
        };
        // A holder and its detached sibling share a geometric candidate.
        for mask in l
            .slots
            .iter()
            .cloned()
            .chain((0..n).filter(|_| !a.free).map(|i| PartSet::one(n, i)))
        {
            let entry = candidates
                .entry(mask.clone())
                .or_insert_with(|| match &leaves {
                    Some(parts) => compound::combine(&a.parts, parts, &mask),
                    None => exact(&a.parts, &mask).map(compound::Candidate::one),
                });
            if matches!(policy, "convex" | "compound") {
                if let Err(error) = entry {
                    return Err(format!(
                        "Owner mask {} needs a different collider. {error}",
                        mask.to_json()
                    ));
                }
            }
        }
        Ok(Self {
            candidates,
            policy: policy.to_string(),
        })
    }
    pub fn selected(&self, mask: &PartSet) -> Option<&compound::Candidate> {
        if self.policy == "innerBox" {
            None
        } else {
            self.candidates.get(mask)?.as_ref().ok()
        }
    }
    pub fn summarize(&self, out: &mut package::Outcome) -> Result<Value> {
        let policy = self.policy.as_str();
        let mut fallback = vec![];
        let mut summary = json!({});
        let mut exact_count = 0;
        let mut compound_count = 0;
        for (owner, control) in out.binding["controller"]["bodies"]
            .as_object()
            .unwrap()
            .clone()
        {
            let mask = PartSet::from_json(&control["members"]).unwrap();
            let candidate = self
                .candidates
                .get(&mask)
                .ok_or("Missing collider candidate")?;
            let pivot = vector(&control["pivot"], "pivot", -2e4, 2e4)?;
            let q: Q = std::array::from_fn(|i| control["rotation"][i].as_f64().unwrap());
            let mut info = json!({"mask":mask,"exact":false,"installed":false});
            match candidate {
                Ok(hull) => {
                    let data = hull.shape(pivot, q);
                    info["shape"] = data.clone();
                    if hull.compound() {
                        compound_count += 1;
                        info["components"] = out.binding["publication"][&owner]["parts"].clone();
                    }
                    info["exact"] = json!(true);
                    info["volumeRatio"] = json!(hull.ratio);
                    if policy != "innerBox" {
                        exact_count += 1;
                        info["installed"] = json!(true);
                        require(
                            out.binding["actors"][&owner]["body"]["shape"] == data,
                            "Controller and collider plan disagree",
                        )?;
                    }
                }
                Err(error) => {
                    if matches!(policy, "convex" | "compound") {
                        return Err(format!("{} needs a different collider. {}", owner, error));
                    }
                    info["reason"] = json!(error);
                    if policy == "auto" {
                        fallback.push(json!({"body":owner,"reason":error}))
                    }
                }
            }
            summary[owner] = info;
        }
        out.report["collision"] = json!({"policy":policy,"convex":exact_count-compound_count,
        "box":summary.as_object().unwrap().len()-exact_count,"fallback":fallback});
        if policy == "compound" {
            out.report["collision"]["compound"] = json!(compound_count);
        }
        Ok(summary)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn execute(pattern: Value, mode: &str) -> Reply {
        let mut d = surface::preset();
        d["pattern"] = pattern;
        d["collision"] = json!(mode);
        handle("compileSolid", &json!({"source":d}), &Files::new())
    }
    fn product(rows: &[Product], name: &str) -> Value {
        serde_json::from_slice(&rows.iter().find(|p| p.id == name).unwrap().data).unwrap()
    }
    fn check(shape: &Value) {
        let points = shape["vertices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                vector(v, "vertex", -1e4, 1e4)
                    .unwrap()
                    .map(|x| x as f32 as f64)
            })
            .collect::<Vec<_>>();
        let mut kept = BTreeSet::new();
        let mut edges = BTreeSet::new();
        let mut volume = 0.;
        for row in shape["triangles"].as_array().unwrap() {
            let ids: [usize; 3] = std::array::from_fn(|i| row[i].as_u64().unwrap() as usize);
            let [a, b, c] = ids.map(|k| points[k]);
            let n = solid::unit(cross(sub(b, a), sub(c, a))).unwrap();
            for p in &points {
                assert!(dot(n, sub(*p, a)) <= 2e-5)
            }
            volume += dot(a, cross(b, c)) / 6.;
            for k in 0..3 {
                kept.insert(ids[k]);
                assert!(edges.insert((ids[k], ids[(k + 1) % 3])));
            }
        }
        assert!(volume > 0. && kept.len() == points.len() && points.len() <= MAX_HULL_VERTICES);
        for (a, b) in edges.iter() {
            assert!(edges.contains(&(*b, *a)))
        }
    }
    #[test]
    fn convex_in_every_owner() {
        let ops = json!({"ops":[{"op":"add","path":"/collision","value":"convex"}]});
        let (report, products) = handle("compileSolid", &ops, &Files::new()).unwrap();
        assert_eq!(report["collision"]["box"], 0);
        let binding = product(&products, "binding");
        let probe = product(&products, "probe");
        for (key, body) in binding["actors"].as_object().unwrap() {
            let s = &body["body"]["shape"];
            assert_eq!(s["type"], "convex");
            check(s);
            let p = probe["entities"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["id"] == *key)
                .unwrap();
            assert_eq!(p["body"]["shape"], *s);
        }
    }
    #[test]
    fn no_fill_across_openings() {
        let x = json!({"type":"masonry","courses":2,"blocks":2,"stagger":0});
        assert!(execute(x.clone(), "convex").is_err());
        let (r, p) = execute(x, "auto").unwrap();
        let a = product(&p, "binding");
        let mut count = 0;
        for (k, v) in a["controller"]["bodies"].as_object().unwrap() {
            let bits = v["members"].as_u64().unwrap().count_ones();
            let shape = &a["actors"][k]["body"]["shape"];
            if bits == 3 {
                assert_eq!(shape["type"], "box");
                count += 1
            } else {
                assert_eq!(shape["type"], "convex");
                check(shape)
            }
        }
        assert_eq!(count, 4);
        assert_eq!(r["collision"]["box"], 4);
    }
    #[test]
    fn cut_cells_preserve_their_volume_and_winding() {
        for seed in 1..=10 {
            for recipe in [
                json!({"type":"radial","divisions":7,"normal":[1,1,2],"centre":ZERO,"seed":seed,"variation":0.17}),
                json!({"type":"voronoi","count":6,"seed":seed}),
                json!({"type":"masonry","blocks":2,"courses":2,"stagger":0.5,"seed":seed,"variation":0.1}),
                json!({"type":"directional","grain":[0.2,0.5,1],"count":5,"seed":seed}),
            ] {
                let (r, p) =
                    execute(recipe.clone(), "auto").unwrap_or_else(|e| panic!("{recipe} {e}"));
                let data = product(&p, "geometry");
                let a = product(&p, "binding");
                let all = (1u64 << r["parts"].as_u64().unwrap()) - 1;
                for (id, k) in data["hulls"].as_object().unwrap() {
                    let mask = k["mask"].as_u64().unwrap();
                    if mask.count_ones() == 1 || mask == all {
                        assert_eq!(k["exact"], true, "{recipe} {id}: {k}");
                    }
                    if k["exact"] == true {
                        check(&a["actors"][id]["body"]["shape"]);
                        assert!((k["volumeRatio"].as_f64().unwrap() - 1.).abs() < 1e-6);
                    }
                }
            }
        }
    }
}
