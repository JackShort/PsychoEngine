//! Convex partitions by planes, Voronoi bisectors and spoke sectors.
//! No rigid body is reserved until both faces of every seam have been checked.
use super::*;
use geometry::{add, dot, scale, sub};
use solid::{Corner, Face, Properties, Shell, area, basis, bounds, centroid, flat, norm, unit};

#[derive(Clone, Copy)]
pub struct Plane {
    n: V,
    point: V,
    id: i32,
}
impl Plane {
    fn distance(self, p: V) -> f64 {
        dot(self.n, sub(p, self.point))
    }
    fn reverse(self) -> Self {
        Self {
            n: scale(self.n, -1.),
            id: -self.id,
            ..self
        }
    }
}
pub struct Partition {
    pub eps: f64,
    pub repeat: f64,
    pub inside: String,
    pub min_volume: f64,
}
pub struct Cell {
    pub name: String,
    pub faces: Shell,
    pub shape: Properties,
}
fn interp(a: Corner, b: Corner, t: f64) -> Result<Corner> {
    let blend = |x, y| x * (1. - t) + y * t;
    Ok(Corner {
        p: std::array::from_fn(|i| blend(a.p[i], b.p[i])),
        normal: unit(std::array::from_fn(|i| blend(a.normal[i], b.normal[i])))?,
        uv: std::array::from_fn(|i| blend(a.uv[i], b.uv[i])),
    })
}
fn distance_class(d: f64, eps: f64) -> i8 {
    if d > eps {
        1
    } else if d < -eps {
        -1
    } else {
        0
    }
}
impl Partition {
    fn clip(&self, faces: &Shell, h: Plane) -> Result<Option<Shell>> {
        let eps = self.eps;
        let (mut keep, mut cut) = (false, false);
        for f in faces {
            for c in &f.ring {
                match distance_class(h.distance(c.p), eps) {
                    1 => cut = true,
                    -1 => keep = true,
                    _ => (),
                }
                if keep && cut {
                    break;
                }
            }
        }
        if !cut {
            return Ok(Some(faces.clone()));
        }
        if !keep {
            return Ok(None);
        }
        let mut next = vec![];
        let mut boundary: Vec<V> = Vec::new();
        let mut remember = |p: V| {
            if !boundary.iter().any(|q| norm(sub(p, *q)) <= eps) {
                boundary.push(p);
            }
        };
        for f in faces {
            let mut ring = Vec::with_capacity(f.ring.len() + 1);
            for i in 0..f.ring.len() {
                let (a, b) = (f.ring[i], f.ring[(i + 1) % f.ring.len()]);
                let (da, db) = (h.distance(a.p), h.distance(b.p));
                let (ia, ib) = (distance_class(da, eps), distance_class(db, eps));
                if ia <= 0 {
                    ring.push(a);
                }
                if ia == 0 {
                    remember(a.p)
                }
                if ia * ib < 0 {
                    let x = interp(a, b, da / (da - db))?;
                    remember(x.p);
                    ring.push(x);
                }
            }
            if ring.len() >= 3 && norm(area(&ring)) > eps * eps * 8. {
                next.push(Face {
                    ring,
                    material: f.material.clone(),
                    source: f.source,
                    section: f.section,
                });
            }
        }
        require(
            boundary.len() >= 3,
            "Cut degenerates to a line. Move the plane or increase the feature size",
        )?;
        let centre = scale(
            boundary.iter().copied().fold(ZERO, add),
            1. / boundary.len() as f64,
        );
        let axes = basis(h.n)?;
        let angle = |p: V| {
            let v = sub(p, centre);
            dot(v, axes.1).atan2(dot(v, axes.0))
        };
        boundary.sort_by(|a, b| angle(*a).total_cmp(&angle(*b)));
        let uv = if h.id < 0 {
            basis(scale(h.n, -1.))?
        } else {
            axes
        };
        let ring = boundary
            .into_iter()
            .map(|p| flat(p, h.n, uv, self.repeat))
            .collect();
        next.push(Face {
            ring,
            material: self.inside.clone(),
            source: None,
            section: h.id,
        });
        Ok(Some(next))
    }
    fn partition_planes(&self, mut pieces: Vec<Shell>, planes: Vec<Plane>) -> Result<Vec<Shell>> {
        for h in planes {
            let mut next = Vec::new();
            let mut split = false;
            for s in pieces {
                let a = self.clip(&s, h)?;
                let b = self.clip(&s, h.reverse())?;
                split |= a.is_some() && b.is_some();
                next.extend(a);
                next.extend(b);
            }
            if !split {
                return Err(format!("Plane {} did not divide any part", h.id));
            }
            require(
                next.len() <= SAFE_MAX_COUNT,
                "A cut exceeds physical part budget",
            )?;
            pieces = next;
        }
        Ok(pieces)
    }
    fn planes(&self, s: &Shell, x: &Value) -> Result<Vec<Shell>> {
        check_keys(x, &["type", "planes"], "pattern")?;
        let mut hs = vec![];
        for (i, entry) in array(&x["planes"], "planes", 1, SAFE_MAX_COUNT)?
            .iter()
            .enumerate()
        {
            check_keys(entry, &["normal", "point"], "plane")?;
            hs.push(Plane {
                id: i as i32 + 1,
                n: unit(vector(&entry["normal"], "normal", -1e4, 1e4)?)?,
                point: vector(&entry["point"], "point", -1e4, 1e4)?,
            });
        }
        self.partition_planes(vec![s.clone()], hs)
    }
    fn masonry(&self, s: &Shell, x: &Value) -> Result<Vec<Shell>> {
        check_keys(
            x,
            &["type", "courses", "blocks", "stagger", "seed", "variation"],
            "pattern",
        )?;
        let (lo, hi) = bounds(s.iter().flat_map(|f| f.ring.iter().map(|v| v.p)));
        let rows = uint(x, "courses", 1, SAFE_MAX_U32, 2)?;
        let blocks = uint(x, "blocks", 1, SAFE_MAX_U32, 3)?;
        let step = (hi[0] - lo[0]) / blocks as f64;
        let height = (hi[1] - lo[1]) / rows as f64;
        let jitter = field(x, "variation", 0., 0.17, 0.)?;
        let stagger = field(x, "stagger", 0., 0.75, 0.5)?;
        let mut seed = uint(x, "seed", 0, u32::MAX, 1)?;
        let mut id = 0;
        let mut row_planes = vec![];
        for i in 1..rows {
            id += 1;
            let y = lo[1] + height * (i as f64 + jitter * (2. * random(&mut seed) - 1.));
            row_planes.push(Plane {
                id,
                n: [0., 1., 0.],
                point: [0., y, 0.],
            });
        }
        let mut cells = Vec::new();
        for (i, row) in self
            .partition_planes(vec![s.clone()], row_planes)?
            .into_iter()
            .enumerate()
        {
            let offset = if i % 2 == 1 && blocks > 1 {
                stagger
            } else {
                0.
            };
            let mut heads = vec![];
            for k in 1..blocks + u32::from(offset > 0.) {
                let x = lo[0] + step * (k as f64 - offset + jitter * (2. * random(&mut seed) - 1.));
                id += 1;
                heads.push(Plane {
                    id,
                    n: [1., 0., 0.],
                    point: [x, 0., 0.],
                });
            }
            cells.extend(self.partition_planes(vec![row], heads)?);
            require(
                cells.len() <= SAFE_MAX_COUNT,
                "Masonry exceeds physical block budget",
            )?;
        }
        Ok(cells)
    }
    fn radial(&self, s: &Shell, x: &Value) -> Result<Vec<Shell>> {
        check_keys(
            x,
            &[
                "type",
                "normal",
                "centre",
                "divisions",
                "variation",
                "seed",
                "offset",
            ],
            "pattern",
        )?;
        let point = vector(&x["centre"], "centre", -1e4, 1e4)?;
        let axis = unit(vector(&x["normal"], "normal", -1e4, 1e4)?)?;
        let (u, v) = basis(axis)?;
        let divisions = uint(x, "divisions", 3, SAFE_MAX_U32, 5)? as usize;
        let variation = field(x, "variation", 0., 0.2, 0.)?;
        let offset = field(x, "offset", -1e4, 1e4, 0.)?;
        let mut seed = uint(x, "seed", 0, u32::MAX, 1)?;
        let mut edges = vec![];
        for i in 0..divisions {
            let theta = offset
                + (i as f64 + variation * (2. * random(&mut seed) - 1.)) * std::f64::consts::TAU
                    / divisions as f64;
            let (sn, cs) = theta.sin_cos();
            edges.push(Plane {
                id: 1 + i as i32,
                n: add(scale(u, -sn), scale(v, cs)),
                point,
            });
        }
        let mut cells = vec![];
        for i in 0..divisions {
            let step = self
                .clip(s, edges[i].reverse())?
                .ok_or("Spoke misses the solid")?;
            let end = edges[(i + 1) % divisions];
            cells.push(
                self.clip(&step, end)?
                    .ok_or("Empty sector. Change the centre or number of spokes")?,
            );
        }
        Ok(cells)
    }
    fn cells(&self, s: &Shell, x: &Value, props: &Properties) -> Result<Vec<Shell>> {
        check_keys(
            x,
            &[
                "type",
                "sites",
                "seed",
                "count",
                "grain",
                "elongation",
                "clusters",
                "spread",
            ],
            "pattern",
        )?;
        let mut seed = uint(x, "seed", 0, u32::MAX, 1)?;
        let kind = x["type"].as_str().unwrap_or("");
        let axis = if let Some(v) = x.get("grain") {
            unit(vector(v, "grain", -1e5, 1e5)?)?
        } else {
            [1., 0., 0.]
        };
        let elongation = field(
            x,
            "elongation",
            1.,
            64.,
            if kind == "directional" { 3. } else { 1. },
        )?;
        let planes = s
            .iter()
            .map(|f| Ok((f.ring[0].p, unit(area(&f.ring))?)))
            .collect::<Result<Vec<_>>>()?;
        let inside = |p: V| planes.iter().all(|(a, n)| dot(*n, sub(p, *a)) < -self.eps);
        let hits = |v: &Value| -> Result<V> {
            let p = vector(v, "site", -1e4, 1e4)?;
            require(inside(p), "All sites must lie strictly inside the solid")?;
            Ok(p)
        };
        let mut sites = Vec::new();
        if let Some(explicit) = x.get("sites") {
            require(
                ["count", "seed", "clusters", "spread"]
                    .iter()
                    .all(|n| x.get(*n).is_none()),
                "Explicit sites replace count, clusters, spread and seed",
            )?;
            for item in array(explicit, "sites", 2, SAFE_MAX_COUNT)? {
                sites.push(hits(item)?)
            }
        } else {
            let count = uint(x, "count", 2, SAFE_MAX_U32, 5)? as usize;
            let clusters = optional(x, "clusters", count)?
                .iter()
                .map(hits)
                .collect::<Result<Vec<_>>>()?;
            require(
                kind != "clustered" || !clusters.is_empty(),
                "Set at least one cluster centre",
            )?;
            require(
                !clusters.is_empty() || x.get("spread").is_none(),
                "Set clusters before spread",
            )?;
            let scale_to_centre = field(x, "spread", 0.01, 1., 0.37)?;
            let (lo, hi) = bounds(props.vertices.iter().copied());
            for _ in 0..count * 96 {
                let candidate =
                    std::array::from_fn(|i| lo[i] + (hi[i] - lo[i]) * random(&mut seed));
                if !inside(candidate) {
                    continue;
                }
                let value = if clusters.is_empty() {
                    candidate
                } else {
                    let a = clusters[sites.len() % clusters.len()];
                    add(a, scale(sub(candidate, a), scale_to_centre))
                };
                sites.push(value);
                if sites.len() == count {
                    break;
                }
            }
            require(
                sites.len() == count,
                "Unable to place enough sites. Specify interior points",
            )?;
        }
        let mut cells = vec![];
        for (i, &a) in sites.iter().enumerate() {
            let mut region = s.clone();
            for (j, &b) in sites.iter().enumerate() {
                if i == j {
                    continue;
                }
                let diff = sub(b, a);
                require(norm(diff) > self.eps * 8., "Sites coincide")?;
                let normal = unit(add(
                    diff,
                    scale(
                        axis,
                        dot(diff, axis) * (1. / (elongation * elongation) - 1.),
                    ),
                ))?;
                let point = scale(add(a, b), 0.5);
                let stride = sites.len().max(1);
                let pair = i32::try_from(
                    i.min(j)
                        .saturating_mul(stride)
                        .saturating_add(i.max(j))
                        .saturating_add(1),
                )
                .map_err(|_| "Voronoi pair ID overflow".to_string())?;
                let h = Plane {
                    n: normal,
                    point,
                    id: if i < j { pair } else { -pair },
                };
                region = self
                    .clip(&region, h)?
                    .ok_or("An empty Voronoi region was produced")?;
            }
            cells.push(region);
        }
        Ok(cells)
    }
    pub fn fracture(&self, s: &Shell, props: &Properties, x: &Value) -> Result<Vec<Cell>> {
        let rings = match x["type"].as_str() {
            Some("planes") => self.planes(s, x)?,
            Some("radial") => self.radial(s, x)?,
            Some("masonry") => self.masonry(s, x)?,
            Some("voronoi" | "clustered" | "directional") => self.cells(s, x, props)?,
            _ => {
                return Err(
                    "Select planes, radial, masonry, voronoi, clustered or directional".into(),
                );
            }
        };
        require(
            (2..=SAFE_MAX_COUNT).contains(&rings.len()),
            "Use a pattern with at least 2 physical pieces",
        )?;
        let mut out = vec![];
        let mut volume = 0.;
        let mut first = ZERO;
        for (i, faces) in rings.into_iter().enumerate() {
            let shape =
                solid::inspect(&faces, self.eps, false).map_err(|e| format!("part{i:02} {e}"))?;
            if shape.volume < self.min_volume {
                return Err(format!(
                    "part{i:02} volume {} m³ is below the minimum. Edit the pattern before compiling",
                    shape.volume
                ));
            }
            volume += shape.volume;
            first = add(first, scale(sub(shape.centre, props.centre), shape.volume));
            out.push(Cell {
                name: format!("part{i:02}"),
                faces,
                shape,
            });
        }
        require(
            (volume - props.volume).abs() / props.volume < 2e-7
                && norm(first) / volume < self.eps * 100.,
            "Partition failed the volume or mass centre check",
        )?;
        Ok(out)
    }
}

fn random(state: &mut u32) -> f64 {
    *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
    (*state as f64 + 0.5) / 4294967296.
}
// Intersect two wound convex faces in their own plane. A staggered course
// has one cap against several smaller caps. Count only the common area.
fn interface(a: &Face, b: &Face, eps: f64) -> Result<Option<(V, f64)>> {
    let n = unit(area(&b.ring))?;
    let mut r = a.ring.clone();
    for k in 0..b.ring.len() {
        let o = b.ring[k].p;
        let x = b.ring[(k + 1) % b.ring.len()].p;
        let normal = unit(geometry::cross(sub(x, o), n))?;
        let mut next = vec![];
        for j in 0..r.len() {
            let v = r[j];
            let w = r[(j + 1) % r.len()];
            let da = dot(normal, sub(v.p, o));
            let db = dot(normal, sub(w.p, o));
            let (ia, ib) = (distance_class(da, eps), distance_class(db, eps));
            if ia <= 0 {
                next.push(v)
            }
            if ia * ib < 0 {
                next.push(interp(v, w, da / (da - db))?)
            }
        }
        if next.len() < 3 {
            return Ok(None);
        }
        r = next;
    }
    let size = norm(area(&r));
    if size <= eps * eps * 16. {
        return Ok(None);
    }
    Ok(Some((centroid(&r), size)))
}

pub fn interfaces(parts: &[Cell], eps: f64) -> Result<Vec<Value>> {
    let mut caps: BTreeMap<i32, Vec<(usize, &Face)>> = BTreeMap::new();
    let mut amounts: BTreeMap<(usize, i32), f64> = BTreeMap::new();
    for (i, part) in parts.iter().enumerate() {
        for f in part.faces.iter().filter(|f| f.section != 0) {
            caps.entry(f.section).or_default().push((i, f));
            amounts.insert((i, f.section), 0.);
        }
    }
    let mut joins = Vec::new();
    let mut seen = BTreeSet::new();
    for (&id, left) in caps.iter().filter(|(id, _)| **id > 0) {
        let right = caps.get(&(-id)).ok_or("A cut has no matching interior")?;
        for &(i, a) in left {
            let n = unit(area(&a.ring))?;
            for &(j, b) in right {
                if let Some((centre, size)) = interface(a, b, eps)? {
                    require(size >= 1e-9, "Join area under 1e-9 m². Adjust the cut")?;
                    require(
                        seen.insert((i.min(j), i.max(j))),
                        "Overlapping seam on a pair of pieces",
                    )?;
                    require(
                        dot(n, unit(area(&b.ring))?) < -0.999999
                            && dot(sub(b.ring[0].p, a.ring[0].p), n).abs() < eps * 8.,
                        "The opposite cap moved",
                    )?;
                    *amounts.get_mut(&(i, id)).unwrap() += size;
                    *amounts.get_mut(&(j, -id)).unwrap() += size;
                    joins.push(json!({"id":format!("patch{i:02}x{j:02}"),"first":parts[i].name,"second":parts[j].name,
                   "centre":centre,"normal":n,"area":size}));
                }
            }
        }
    }
    for (key, group) in caps {
        for (i, f) in group {
            let full = norm(area(&f.ring));
            require(
                (amounts[&(i, key)] - full).abs() <= full * 1e-6 + eps * eps * 5.,
                "Interior surface area mismatch across a seam",
            )?;
        }
    }
    require(
        joins.len() <= SAFE_MAX_COUNT,
        "The chosen pattern exceeds join budget",
    )?;
    Ok(joins)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conservation_and_paired_surfaces() {
        let (faces, eps) = solid::read(&solid::stone(), 1.).unwrap();
        let shape = solid::inspect(&faces, eps, true).unwrap();
        assert!((shape.volume - 1.75 * 1.08 * 0.7).abs() < 1e-11);
        let cut = Partition {
            eps,
            repeat: 2.,
            inside: "cut".into(),
            min_volume: 0.,
        };
        for seed in 1..=36 {
            for pattern in [
                json!({"type":"planes","planes":[{"normal":[1,0,0],"point":ZERO},{"normal":[0,1,0],"point":ZERO}]}),
                json!({"type":"radial","centre":ZERO,"normal":[0,0,1],"divisions":3+seed%6,"seed":seed,"variation":0.16}),
                json!({"type":"masonry","courses":3,"blocks":3,"variation":0.12,"seed":seed}),
                json!({"type":"voronoi","count":2+seed%10,"seed":seed}),
                json!({"type":"directional","count":5,"grain":[1,2,3],"seed":seed}),
                json!({"type":"clustered","count":6,"seed":seed,"clusters":[[0.2,0,0],[-0.2,0,0]]}),
            ] {
                let parts = cut
                    .fracture(&faces, &shape, &pattern)
                    .unwrap_or_else(|e| panic!("{pattern} {e}"));
                let links = interfaces(&parts, eps).unwrap_or_else(|e| panic!("{pattern} {e}"));
                assert!(links.len() >= parts.len() - 1);
                for part in parts {
                    let m = solid::inspect(&part.faces, eps, true).unwrap();
                    assert!(m.volume > 0.);
                    assert_eq!(m.volume, part.shape.volume);
                }
            }
        }
    }
}
