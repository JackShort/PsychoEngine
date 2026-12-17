//! Validate one physical rest mesh, keeping split render UVs independent.
use super::*;
type Face = [usize; 3];
type Pair = [usize; 2];
type Side = (usize, usize, usize);
type Weights = BTreeMap<usize, f64>;
pub(super) struct Mesh {
    pub xyz: Vec<Point>,
    pub index: BTreeMap<String, usize>,
    pub faces: Vec<Face>,
    pub links: Vec<Pair>,
    pub hinges: Vec<[usize; 4]>,
    pub areas: Vec<f64>,
    pub groups: BTreeMap<String, Weights>,
    pub edge_groups: BTreeMap<String, Vec<usize>>,
    pub names: Value,
    pub surface: Value,
    pub render: Value,
    pub stitches: Value,
    pub diagnostics: Value,
}
fn pair(a: usize, b: usize) -> Pair {
    [a.min(b), a.max(b)]
}
fn label(v: &Value, path: &str) -> ResultOf<String> {
    if let Some(x) = v.as_u64() {
        return Ok(x.to_string());
    }
    Ok(name(v, path)?.to_owned())
}
fn ids(raw: &Value, key: &str, n: usize, unique: bool) -> ResultOf<Vec<String>> {
    let Some(list) = raw.get(key) else {
        return Ok((0..n)
            .map(|i| {
                if key == "panels" {
                    "panel".to_owned()
                } else {
                    i.to_string()
                }
            })
            .collect());
    };
    let names = array(list, key, n, n)?
        .iter()
        .map(|e| label(e, key))
        .collect::<ResultOf<Vec<_>>>()?;
    if unique && names.iter().collect::<BTreeSet<_>>().len() != n {
        return problem(key, "duplicate ID");
    }
    Ok(names)
}
fn vertex(index: &BTreeMap<String, usize>, v: &Value) -> ResultOf<usize> {
    let id = label(v, "vertex")?;
    index
        .get(&id)
        .copied()
        .ok_or_else(|| format!("vertex: unknown ID {id}"))
}
fn chain(index: &BTreeMap<String, usize>, data: &Value, path: &str) -> ResultOf<Vec<usize>> {
    array(data, path, 1, index.len())?
        .iter()
        .map(|x| vertex(index, x))
        .collect()
}

pub(super) fn weights(
    index: &BTreeMap<String, usize>,
    raw: &Value,
    path: &str,
) -> ResultOf<Weights> {
    let mut selected = BTreeMap::new();
    if let Some(values) = raw.as_object() {
        if values.len() > index.len() {
            return problem(path, "too many weights");
        }
        for (id, x) in values {
            let i = index
                .get(id)
                .ok_or_else(|| format!("{path}: missing vertex {id}"))?;
            let w = scalar(x, path, 0., 1.)?;
            if w > 0. {
                selected.insert(*i, w);
            }
        }
    } else {
        for i in chain(index, raw, path)? {
            if selected.insert(i, 1.).is_some() {
                return problem(path, "duplicate selected vertex");
            }
        }
    }
    if selected.is_empty() {
        return problem(path, "empty selection");
    }
    Ok(selected)
}

fn groups(
    raw: &Value,
    index: &BTreeMap<String, usize>,
    links: &[Pair],
    names: &mut Value,
) -> ResultOf<(BTreeMap<String, Weights>, BTreeMap<String, Vec<usize>>)> {
    let mut groups = BTreeMap::new();
    let mut edges = BTreeMap::new();
    let empty = json!({});
    for key in ["groups", "edgeGroups"] {
        let mut tokens = BTreeMap::new();
        let source = object(raw.get(key).unwrap_or(&empty), key)?;
        if source.len() > 96 {
            return problem(key, "maximum 96 named selections per domain");
        }
        for (id, items) in source {
            name(&json!(id), key)?;
            allocate(&mut tokens, id)?;
            if key == "groups" {
                groups.insert(id.clone(), weights(index, items, id)?);
            } else {
                let mut selected = BTreeSet::new();
                for row in array(items, id, 1, links.len())? {
                    let r = array(row, id, 2, 2)?;
                    let edge = pair(vertex(index, &r[0])?, vertex(index, &r[1])?);
                    let position = links
                        .binary_search(&edge)
                        .map_err(|_| format!("{id}: pair is not an edge"))?;
                    if !selected.insert(position) {
                        return problem(id, "duplicate edge");
                    }
                }
                edges.insert(id.clone(), selected.into_iter().collect());
            }
        }
        names[key] = json!(tokens);
    }
    Ok((groups, edges))
}

fn stitches(
    raw: &Value,
    index: &BTreeMap<String, usize>,
    sides: &BTreeMap<Pair, Vec<Side>>,
    names: &mut Value,
) -> ResultOf<(Value, BTreeSet<Pair>)> {
    let mut ids = BTreeMap::new();
    let mut twins = BTreeSet::new();
    let (mut keys, mut segments, mut pairs, mut compliance, mut load, mut duration) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let list = json!([]);
    for seam in array(raw.get("seams").unwrap_or(&list), "seams", 0, 32)? {
        fields(
            seam,
            "seam",
            &["id", "left", "right", "compliance", "breakLoad", "duration"],
        )?;
        let id = name(&seam["id"], "seam.id")?;
        let token = allocate(&mut ids, id)?;
        let left = chain(index, &seam["left"], id)?;
        let right = chain(index, &seam["right"], id)?;
        if left.len() < 2
            || left.len() != right.len()
            || left
                .iter()
                .chain(right.iter())
                .collect::<BTreeSet<_>>()
                .len()
                != 2 * left.len()
        {
            return problem(id, "use equal, disjoint chains with at least two stitches");
        }
        if keys.len() + left.len() > 64 {
            return problem("stitches", "maximum 64 active segments");
        }
        for chain in [&left, &right] {
            for edge in chain.windows(2) {
                if sides.get(&pair(edge[0], edge[1])).map(|s| s.len()) != Some(1) {
                    return problem(id, "stitch consecutive boundary nodes");
                }
            }
        }
        let elastic = numeric(seam, "compliance", 0., 0., 25.)?;
        let threshold = numeric(seam, "breakLoad", 0., 0., 50000.)?;
        let ticks = integer(seam, "duration", 1, 1, 65535)?;
        for (k, (&a, &b)) in left.iter().zip(&right).enumerate() {
            if sides.contains_key(&pair(a, b)) || !twins.insert(pair(a, b)) {
                return problem(
                    id,
                    "a stitch must connect separate unstretched boundaries exactly once",
                );
            }
            keys.push(token);
            segments.push(k);
            pairs.extend([a, b]);
            compliance.push(elastic);
            load.push(threshold);
            duration.push(ticks);
        }
    }
    names["seams"] = json!(ids);
    let result = json!({"count":keys.len(),"seam":pad(keys,64,0),"segment":pad(segments,64,0),
        "pairs":pad(pairs,128,0),"compliance":pad(compliance,64,0.),"load":pad(load,64,0.),"duration":pad(duration,64,0)});
    Ok((result, twins))
}

fn check_fans(
    faces: &[Face],
    incident: &[Vec<usize>],
    sides: &BTreeMap<Pair, Vec<Side>>,
    names: &[String],
) -> ResultOf<()> {
    for (v, fan) in incident.iter().enumerate() {
        if fan.is_empty() {
            return problem(&names[v], "orphan vertex");
        }
        let mut remaining: BTreeSet<_> = fan.iter().copied().collect();
        let mut stack = vec![fan[0]];
        while let Some(f) = stack.pop() {
            if !remaining.remove(&f) {
                continue;
            }
            for u in faces[f] {
                if u != v {
                    stack.extend(sides[&pair(u, v)].iter().map(|side| side.2));
                }
            }
        }
        if !remaining.is_empty() {
            return problem(
                &names[v],
                "non-manifold vertex has disconnected triangle fans",
            );
        }
    }
    Ok(())
}

fn boundary_loops(
    boundary: &BTreeMap<usize, usize>,
    labels: &[String],
) -> ResultOf<Vec<Vec<String>>> {
    let mut visited = BTreeSet::new();
    let mut loops = Vec::new();
    for &start in boundary.keys() {
        if visited.contains(&start) {
            continue;
        }
        let mut at = start;
        let mut path = Vec::new();
        while visited.insert(at) {
            path.push(labels[at].clone());
            at = *boundary.get(&at).ok_or("mesh.boundary: open rim")?;
        }
        if at != start || path.len() < 3 {
            return problem("mesh.boundary", "inconsistent loop");
        }
        loops.push(path);
    }
    Ok(loops)
}

pub(super) fn cook(raw: &Value) -> ResultOf<Mesh> {
    fields(
        raw,
        "mesh",
        &[
            "positions",
            "triangles",
            "ids",
            "faceIds",
            "uv",
            "cornerUV",
            "groups",
            "edgeGroups",
            "seams",
            "panels",
        ],
    )?;
    let xyz = array(&raw["positions"], "mesh.positions", 3, 96)?
        .iter()
        .map(|v| point(v, "mesh.positions"))
        .collect::<ResultOf<Vec<_>>>()?;
    let n = xyz.len();
    let triangles = array(&raw["triangles"], "mesh.triangles", 1, 160)?;
    let labels = ids(raw, "ids", n, true)?;
    let index: BTreeMap<_, _> = labels
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, name)| (name, i))
        .collect();
    let panels = ids(raw, "panels", triangles.len(), false)?;
    let face_ids = ids(raw, "faceIds", triangles.len(), true)?;
    let mut names = json!({"nodes":index,"faces":face_ids});
    let mut panel_ids = BTreeMap::new();
    for panel in &panels {
        if !panel_ids.contains_key(panel) {
            allocate(&mut panel_ids, panel)?;
        }
    }
    names["panels"] = json!(panel_ids);
    let texture = raw
        .get("uv")
        .map(|v| array(v, "mesh.uv", n, n))
        .transpose()?;
    let corners = raw
        .get("cornerUV")
        .map(|v| array(v, "mesh.cornerUV", triangles.len(), triangles.len()))
        .transpose()?;
    let mut faces = Vec::new();
    let mut areas = Vec::new();
    let mut seen = BTreeSet::new();
    let mut sides: BTreeMap<Pair, Vec<Side>> = BTreeMap::new();
    let mut incident = vec![vec![]; n];
    let mut uv = vec![[0.; 2]; n];
    let mut first = vec![None; n];
    let mut missing = BTreeSet::new();
    let mut split = BTreeSet::new();
    let mut views = BTreeMap::new();
    let mut mapping = Vec::new();
    let mut texcoords = Vec::new();
    let mut render_sources = Vec::new();
    let mut render_faces = Vec::new();
    let mut all_uv = Vec::new();
    for (i, data) in triangles.iter().enumerate() {
        let path = format!("mesh.triangles[{i}]");
        let mut t = [0; 3];
        for (k, id) in array(data, &path, 3, 3)?.iter().enumerate() {
            t[k] = uint(id, &path, 0, n - 1)?;
        }
        let mut key = t;
        key.sort();
        if !seen.insert(key) {
            return problem(&path, "duplicate face");
        }
        let [a, b, c] = t;
        let area = length(cross(sub(xyz[b], xyz[a]), sub(xyz[c], xyz[a]))) * 0.5;
        // The guest consumes f32 positions, so validate the actual wire resolution too.
        let packed = |v: usize| xyz[v].map(|x| x as f32 as f64);
        if area < 3e-10
            || length(cross(sub(packed(b), packed(a)), sub(packed(c), packed(a)))) < 6e-10
        {
            return problem(&path, "degenerate triangle at live precision");
        }
        areas.push(area);
        faces.push(t);
        let mut corner = [[0.; 2]; 3];
        let mut packed_face = 0u32;
        let row = corners
            .map(|all| array(&all[i], "mesh.cornerUV", 3, 3))
            .transpose()?;
        for k in 0..3 {
            let v = t[k];
            let w = t[(k + 1) % 3];
            if length(sub(packed(v), packed(w))) < 1e-7 {
                return problem(&path, "collapsed edge at live precision");
            }
            let side = sides.entry(pair(v, w)).or_default();
            side.push((v, w, i));
            if side.len() > 2 {
                return problem(&path, "non-manifold edge");
            }
            let tex = row
                .map(|r| &r[k])
                .filter(|x| !x.is_null())
                .or_else(|| texture.map(|u| &u[v]));
            let coords = match tex {
                Some(value) if !value.is_null() => vecn::<2>(value, "mesh.uv", -10000., 10000.)?,
                _ => {
                    missing.insert(v);
                    [0., 0.]
                }
            };
            corner[k] = coords;
            if incident[v].is_empty() {
                first[v] = Some([
                    i as f64,
                    usize::from(k == 1) as f64,
                    usize::from(k == 2) as f64,
                    0.,
                ]);
                uv[v] = coords;
            } else {
                if panels[incident[v][0]] != panels[i] {
                    return problem(&path, "a physical node spans different panels");
                }
                if uv[v] != coords {
                    split.insert(v);
                }
            }
            incident[v].push(i);
            let view = (v, coords.map(|x| if x == 0. { 0 } else { x.to_bits() }));
            let id = *views.entry(view).or_insert_with(|| {
                texcoords.push(coords);
                mapping.push(first[v].unwrap());
                render_sources.push(labels[v].clone());
                mapping.len() - 1
            });
            packed_face |= (id as u32) << (10 * k);
        }
        all_uv.push(corner);
        render_faces.push(packed_face);
    }
    if sides.len() > 256 {
        return problem("mesh.links", "more than 256 physical edges");
    }
    if mapping.len() > 512 {
        return problem("mesh.render", "more than 512 render vertices");
    }
    let mut links = Vec::new();
    let mut hinges = Vec::new();
    let mut rim = BTreeMap::new();
    let mut fallback = Vec::new();
    let mut directions = Vec::new();
    for (&[a, b], s) in &sides {
        let (p, q, face) = s[0];
        if s.len() == 1 {
            if rim.insert(p, q).is_some() {
                return problem(&labels[p], "branching non-manifold rim");
            }
        } else {
            let (u, v, other) = s[1];
            if p != v || q != u {
                return problem(
                    "mesh.winding",
                    format!("faces {face} and {other} have the same edge direction"),
                );
            }
            let opposite = |i: usize| {
                faces[i]
                    .iter()
                    .copied()
                    .find(|&x| x != p && x != q)
                    .unwrap()
            };
            hinges.push([p, q, opposite(face), opposite(other)]);
        }
        let at = |id| all_uv[face][faces[face].iter().position(|&x| x == id).unwrap()];
        let [x, y] = at(a);
        let [u, v] = at(b);
        let mag = (u - x).hypot(v - y);
        let direction = if mag <= 1e-10 || missing.contains(&a) || missing.contains(&b) {
            fallback.push([labels[a].clone(), labels[b].clone()]);
            [1., 0.]
        } else {
            [(u - x) / mag, (v - y) / mag]
        };
        directions.push(direction);
        links.push([a, b]);
    }
    if hinges.len() > 224 {
        return problem("mesh.hinges", "more than 224 bending hinges");
    }
    check_fans(&faces, &incident, &sides, &labels)?;
    names["boundaryLoops"] = json!(boundary_loops(&rim, &labels)?);
    names["renderSources"] = json!(render_sources);
    let (groups, edge_groups) = groups(raw, &index, &links, &mut names)?;
    let (stitches, twins) = stitches(raw, &index, &sides, &mut names)?;
    for i in 0..n {
        for j in 0..i {
            if panels[incident[i][0]] == panels[incident[j][0]]
                && !twins.contains(&[j, i])
                && xyz[i].map(|x| x as f32) == xyz[j].map(|x| x as f32)
            {
                return problem(
                    &labels[i],
                    format!("coincident with {} on the same panel", labels[j]),
                );
            }
        }
    }
    let packed = |v: &[Face]| v.iter().flatten().copied().collect::<Vec<_>>();
    let surface = json!({"version":1,"vertices":n,"triangles":faces.len(),"edges":links.len(),"bends":hinges.len(),
        "rest":pad(xyz.clone(),96,[0.;3]),"uv":pad(uv,96,[0.;2]),"faces":pad(packed(&faces),480,0),
        "links":pad(links.iter().flatten().copied().collect(),512,0),
        "hinges":pad(hinges.iter().flatten().copied().collect(),896,0),
        "directions":pad(directions,256,[1.,0.])});
    let r = mapping.len();
    let secondary = mapping.split_off(r.min(256));
    let render = json!({"vertices":r,"triangles":faces.len(),"uv":pad(texcoords,512,[0.;2]),
        "mapA":pad(mapping,256,[0.;4]),"mapB":pad(secondary,256,[0.;4]),"faces":pad(render_faces,768,0)});
    let diagnostics = json!({"boundaryLoops":names["boundaryLoops"].as_array().unwrap().len(),
        "boundaryEdges":rim.len(),"uvSplitVertices":split.len(),"missingUvVertices":missing.len(),
        "uvFallbackLinks":fallback,"mapping":{"vertices":r,"unmapped":0,"signedOffsetM":0,"maxRestErrorM":0}});
    Ok(Mesh {
        xyz,
        index,
        faces,
        links,
        hinges,
        areas,
        groups,
        edge_groups,
        names,
        surface,
        render,
        stitches,
        diagnostics,
    })
}
