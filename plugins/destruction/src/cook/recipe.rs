use super::*;

#[derive(Debug)]
pub struct Part {
    pub name: String,
    pub key: u32,
    pub centre: V,
    pub size: V,
    pub profile: String,
    pub physics: Value,
    pub origin: Value,
    pub tint: String,
    pub mass: f64,
    pub volume: f64,
    pub solid: Option<solid::Properties>,
}
pub struct Bond {
    pub label: String,
    pub key: u32,
    /// Part indices, lowest first.
    pub edge: [usize; 2],
    pub centre: V,
    pub value: Value,
    pub material: String,
    pub physics: Value,
    pub origin: Value,
    pub strength: f64,
    pub retention: f64,
    pub brittle: f64,
}
impl Bond {
    /// The edge as the `Links` record of an assembly of `parts` parts holds it.
    pub fn written(&self, parts: usize) -> Value {
        let mut edge = Edge::Pair(self.edge.map(|i| i as u32));
        edge.fit(parts);
        edge.to_json()
    }
}
pub struct Assembly {
    pub name: String,
    pub parts: Vec<Part>,
    pub joins: Vec<Bond>,
    pub groups: BTreeMap<String, PartSet>,
    pub pins: PartSet,
    pub anchors: Vec<Value>,
    pub support: Option<String>,
    pub rest: V,
    pub velocity: V,
    pub spin: V,
    pub query_motion: bool,
    pub body: Option<Value>,
    pub free: bool,
    /// The most bodies to prepare for loose groups.
    pub limit: usize,
    /// Look for connected sets until `limit`. A wide assembly has far too many of them.
    pub search: bool,
    /// Groups that get a body in any case.
    pub clusters: Vec<PartSet>,
    pub split: bool,
    pub active: u32,
    pub rate: u32,
    pub impulse: f64,
    pub radius: f64,
    pub floor: f64,
    pub capacity: u32,
    pub effects: Option<Value>,
}

fn optional_vector(source: &Value, name: &str, max: f64) -> Result<V> {
    match source.get(name) {
        Some(v) => vector(v, name, -max, max),
        None => Ok(ZERO),
    }
}
fn profile<'a>(row: &'a Value, default: &'a str) -> Result<&'a str> {
    match row.get("material") {
        Some(v) => v.as_str().ok_or_else(|| "Expected a named material".into()),
        None => Ok(default),
    }
}
fn layered(
    kind: &str,
    doc: &Value,
    row: &Value,
    scope: &str,
    inherit: bool,
) -> Result<(Value, Value)> {
    let base = if inherit { doc.get("properties") } else { None };
    let mut effective = author::resolve(kind, base)?;
    let local = row.get("properties");
    let selected = author::resolve(kind, local)?;
    let mut origin = json!({});
    for (k, v) in selected.as_object().unwrap() {
        if local.and_then(|props| props.get(k)).is_some() {
            effective[k] = v.clone();
            origin[k] = json!(format!("{scope}/{}", row["id"].as_str().unwrap()));
        } else if base.and_then(|props| props.get(k)).is_some() {
            origin[k] = json!(format!("collection/{}", doc["id"].as_str().unwrap()));
        } else {
            origin[k] = json!(format!("preset/{kind}"));
        }
    }
    Ok((effective, origin))
}

fn piece(collection: &str, x: &Value, default: &str, doc: &Value) -> Result<Part> {
    check_keys(
        x,
        &["id", "centre", "size", "material", "properties", "color"],
        "piece",
    )?;
    let name = id(&x["id"], "piece.id")?;
    let key = tag(&json!([collection, "part", name]));
    let centre = vector(&x["centre"], "centre", -10000., 10000.)?;
    let size = vector(&x["size"], "size", 0.002, 2000.)?;
    let kind = profile(x, default)?;
    let (physics, origin) = layered(kind, doc, x, "region", true)?;
    let volume = size[0] * size[1] * size[2];
    let mass = volume * physics["density"].as_f64().unwrap();
    require(
        (0.001..=1e6).contains(&mass),
        &format!("{name} mass outside [0.001, 1000000] kg"),
    )?;
    let default = match kind {
        "wood" => "#925832",
        "brick" => "#b05438",
        "metal" => "#6b848c",
        "ice" => "#8bcfdd",
        "crystal" => "#526ad4",
        "glass" => "#8abbd1",
        "ceramic" => "#e4b887",
        "concrete" => "#a7a598",
        _ => "#887d6f",
    };
    let tint = x
        .get("color")
        .map_or(Some(default), Value::as_str)
        .ok_or("Expected #rrggbb")?;
    require(
        tint.starts_with('#')
            && tint.len() == 7
            && tint[1..].bytes().all(|b| b.is_ascii_hexdigit()),
        "Expected #rrggbb",
    )?;
    Ok(Part {
        name,
        key,
        centre,
        size,
        profile: kind.to_string(),
        physics,
        origin,
        tint: tint.into(),
        mass,
        volume,
        solid: None,
    })
}

pub fn names<'a>(parts: &'a [Part], mask: &PartSet) -> Vec<&'a str> {
    mask.iter().map(|i| parts[i].name.as_str()).collect()
}

fn places(parts: &[Part]) -> BTreeMap<&str, usize> {
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.as_str(), i))
        .collect()
}

fn pair_contact(a: &Part, b: &Part, max_gap: f64) -> Result<Option<(V, V, f64)>> {
    let mut contact = None;
    let mut coord = ZERO;
    let mut face = ZERO;
    let mut area = 1.;
    for k in 0..3 {
        let low = (a.centre[k] - a.size[k] * 0.5).max(b.centre[k] - b.size[k] * 0.5);
        let high = (a.centre[k] + a.size[k] * 0.5).min(b.centre[k] + b.size[k] * 0.5);
        let overlap = high - low;
        coord[k] = (low + high) * 0.5;
        if overlap < -max_gap - 1e-8 {
            return Ok(None);
        }
        if overlap <= 1e-8 {
            if contact.is_some() {
                return Ok(None);
            }
            contact = Some(k);
            face[k] = (b.centre[k] - a.centre[k]).signum();
        } else {
            area *= overlap
        }
    }
    require(
        contact.is_some(),
        &format!("Overlapping regions {} and {}", a.name, b.name),
    )?;
    Ok(Some((coord, face, area)))
}
fn bind(doc: &Value, kind: &str, parts: &[Part]) -> Result<Vec<Bond>> {
    let name = doc["id"].as_str().unwrap();
    let gap = field(doc, "joinGap", 0., 0.25, 0.)?;
    let automatic = flag(doc, "automatic", true)?;
    let mut edges = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut joins = vec![];
    let places = places(parts);
    let index = |v: &Value| -> Result<usize> {
        v.as_str()
            .and_then(|name| places.get(name).copied())
            .ok_or_else(|| format!("Unknown member {v}"))
    };
    let pair = |a: usize, b: usize| [a.min(b), a.max(b)];
    let explicit = optional(doc, "joins", MAX_BONDS)?;
    for item in explicit {
        check_keys(
            item,
            &[
                "id",
                "first",
                "second",
                "area",
                "normal",
                "centre",
                "material",
                "threshold",
                "properties",
            ],
            "join",
        )?;
        id(&item["id"], "join.id")?;
        let a = index(&item["first"])?;
        let b = index(&item["second"])?;
        require(
            a != b && edges.insert(pair(a, b)),
            "Use one join per distinct pair",
        )?;
        let n = vector(&item["normal"], "normal", -1., 1.)?;
        require(
            (geometry::dot(n, n) - 1.).abs() <= 1e-6,
            "Use a unit join normal",
        )?;
    }
    let mut proposed = explicit.to_vec();
    // A cut solid already supplies the matched physical interfaces. The
    // bounding boxes overlap at oblique cuts and must not create joins.
    for (i, a) in parts.iter().enumerate() {
        for (j, b) in parts.iter().enumerate().skip(i + 1) {
            if a.solid.is_some() && b.solid.is_some() {
                continue;
            }
            if let Some((centre, normal, area)) = pair_contact(a, b, gap)? {
                if !automatic || edges.contains(&[i, j]) {
                    continue;
                }
                let axis = normal
                    .iter()
                    .position(|v| v.abs() > 0.5)
                    .ok_or("Missing join direction")?;
                let Some((centre, area)) = join_patch(parts, a, b, axis, centre, area) else {
                    continue;
                };
                let label = format!("seam.{}.{}", a.name, b.name);
                let label = if label.len() > 56 {
                    format!("seam.{:08x}.{:08x}", a.key, b.key)
                } else {
                    label
                };
                proposed.push(json!({"id":label,"first":a.name,"second":b.name,
                    "centre":centre,"normal":normal,"area":area}));
            }
        }
    }
    require(
        proposed.len() <= MAX_BONDS,
        &format!("Assembly exceeds {MAX_BONDS} joins"),
    )?;
    for src in proposed {
        let label = src["id"].as_str().unwrap().to_owned();
        let key = tag(&json!([name, label]));
        require(keys.insert(key), "Join names or numeric keys collide")?;
        let edge = pair(index(&src["first"])?, index(&src["second"])?);
        let centre = vector(&src["centre"], "join.centre", -20000., 20000.)?;
        let area = number(&src["area"], "join.area", 1e-9, 1e8)?;
        let material = profile(&src, kind)?.to_owned();
        // A named join material starts a fresh profile, as in the library.
        let (values, origin) =
            layered(&material, doc, &src, "join", src.get("material").is_none())?;
        let retention = values["retention"].as_f64().unwrap();
        let brittle = values["brittleness"].as_f64().unwrap();
        let strength = field(
            &src,
            "threshold",
            1e-6,
            1e6,
            values["resistance"].as_f64().unwrap() * area.sqrt(),
        )?;
        require(
            (0.000001..=1e6).contains(&strength),
            "Join strength outside the live range",
        )?;
        joins.push(Bond {
            label,
            key,
            edge,
            centre,
            material,
            physics: values,
            origin,
            strength,
            brittle,
            retention,
            value: src,
        });
    }
    joins.sort_by_key(|b| b.key);
    Ok(joins)
}

pub fn read(doc: &Value) -> Result<Assembly> {
    with_solids(doc, &BTreeMap::new())
}
pub fn with_solids(doc: &Value, solids: &BTreeMap<String, solid::Properties>) -> Result<Assembly> {
    check_keys(
        doc,
        &[
            "id",
            "version",
            "material",
            "properties",
            "pieces",
            "joins",
            "anchors",
            "free",
            "support",
            "groups",
            "joinGap",
            "collision",
            "automatic",
            "rest",
            "velocity",
            "spin",
            "motion",
            "body",
            "poolLimit",
            "clusters",
            "split",
            "active",
            "rate",
            "impulseScale",
            "impactRadius",
            "impactFloor",
            "cosmeticPieces",
            "effects",
        ],
        "source",
    )?;
    require(doc["version"] == 1, "Expected source version 1")?;
    if let Some(v) = doc.get("collision") {
        require(
            v == "bounds" || v == "compound",
            "Assembly collision expects bounds or compound",
        )?;
    }
    if let Some(mode) = doc.get("motion") {
        require(
            mode == "query" || mode == "snapshot",
            "motion expects snapshot or query",
        )?;
    }
    if let Some(body) = doc.get("body") {
        check_keys(
            body,
            &[
                "terrain",
                "canSleep",
                "ccd",
                "lockRotation",
                "gravityScale",
                "linearDamping",
                "angularDamping",
                "buoyancy",
            ],
            "body",
        )?;
        for key in ["terrain", "canSleep", "ccd", "lockRotation"] {
            flag(body, key, false)?;
        }
        field(body, "gravityScale", -100., 100., 1.)?;
        field(body, "linearDamping", 0., 1000., 0.)?;
        field(body, "angularDamping", 0., 1000., 0.)?;
        field(body, "buoyancy", 0., 100., 0.)?;
    }
    let name = id(&doc["id"], "collection.id")?;
    let kind = profile(doc, "stone")?;
    author::resolve(kind, doc.get("properties"))?;
    let mut parts = array(&doc["pieces"], "pieces", 1, MAX_PARTS)?
        .iter()
        .map(|p| piece(&name, p, kind, doc))
        .collect::<Result<Vec<_>>>()?;
    parts.sort_by(|a, b| a.name.cmp(&b.name));
    for p in &mut parts {
        if let Some(shape) = solids.get(&p.name) {
            p.volume = shape.volume;
            p.mass = p.volume * p.physics["density"].as_f64().unwrap();
            require(
                (0.001..=1e6).contains(&p.mass),
                "Solid outside supported mass range",
            )?;
            p.solid = Some(shape.clone());
        }
    }
    let n = parts.len();
    let wide = n > N;
    let mut groups = BTreeMap::new();
    let mut keys = BTreeSet::new();
    for (i, p) in parts.iter().enumerate() {
        require(keys.insert(p.key), "Part names or numeric keys collide")?;
        groups.insert(p.name.clone(), PartSet::one(n, i));
    }
    if let Some(v) = doc.get("groups") {
        let listed = v.as_object().ok_or("groups expects a mapping")?;
        let most = n.max(96);
        require(
            listed.len() <= most,
            &format!("Limit named groups to {most}"),
        )?;
        let places = places(&parts);
        for (group, row) in listed {
            id(&json!(group), "group")?;
            let mut mask = PartSet::sized(n);
            for member in array(row, "members", 1, n.max(N))? {
                let i = member
                    .as_str()
                    .and_then(|name| places.get(name).copied())
                    .ok_or("Unknown group member")?;
                require(!mask.has(i), "Group contains duplicate members")?;
                mask.mark(i, true);
            }
            require(
                groups.insert(group.clone(), mask).is_none(),
                "Group name duplicates a part",
            )?;
        }
    }
    let mut pins = PartSet::sized(n);
    let free = flag(doc, "free", false)?;
    let target = doc
        .get("support")
        .map(|v| id(v, "support"))
        .transpose()?
        .unwrap_or_else(|| "world".into());
    let mut anchors = vec![];
    for g in optional(doc, "anchors", n.max(N))? {
        let k = id(g, "anchor")?;
        let m = groups
            .get(&k)
            .ok_or_else(|| format!("Unknown anchor {k}"))?;
        require(!pins.overlaps(m), "Duplicate anchor on a member")?;
        pins.add(m);
        anchors.push(json!({"group":k,"target":target}));
    }
    let support = (target != "world").then_some(target);
    require(
        !free || pins.is_empty(),
        "Free assemblies cannot have anchors",
    )?;
    require(
        support.is_none() || !pins.is_empty(),
        "An explicit support needs an anchor",
    )?;
    if let Some(s) = &support {
        require(
            s != &name && !s.starts_with(&(name.clone() + ".")),
            "Use a separate external support ID",
        )?;
    }
    let joins = bind(doc, kind, &parts)?;
    require(
        joins.iter().all(|b| keys.insert(b.key)),
        "A part and a connection share a numeric key",
    )?;
    let adj = graph::neighbours(n, joins.iter());
    let mut clusters = vec![];
    for g in optional(doc, "clusters", MAX_POOL)? {
        let k = id(g, "cluster")?;
        let set = groups
            .get(&k)
            .ok_or_else(|| format!("Unknown cluster {k}"))?;
        require(
            set.first()
                .is_some_and(|i| graph::flood(&adj, i, set) == *set),
            &format!("The parts of cluster {k} do not hang together"),
        )?;
        clusters.push(set.clone());
    }
    // No assembly has more connected sets than it has sets.
    let sets = 1usize
        .checked_shl(n as u32)
        .map_or(MAX_POOL, |x| MAX_POOL.min(x - 1))
        .max(P) as u32;
    let limit = uint(
        doc,
        "poolLimit",
        1,
        sets,
        if wide { sets } else { P as u32 },
    )?;
    let rate = if wide {
        joins.len().div_ceil(B / 8).max(8)
    } else {
        8
    };
    Ok(Assembly {
        name,
        parts,
        joins,
        pins,
        groups,
        anchors,
        support,
        free,
        rest: optional_vector(doc, "rest", 10000.)?,
        velocity: optional_vector(doc, "velocity", 1000.)?,
        spin: optional_vector(doc, "spin", 100.)?,
        query_motion: doc["motion"] == "query",
        body: doc.get("body").cloned(),
        limit: limit as usize,
        search: !wide || doc.get("poolLimit").is_some(),
        clusters,
        split: flag(doc, "split", false)?,
        active: uint(doc, "active", 1, n.max(N) as u32, n.max(N) as u32)?,
        rate: uint(doc, "rate", 1, MAX_BONDS as u32, rate as u32)?,
        impulse: field(doc, "impulseScale", 0., 1e4, 0.)?,
        radius: field(doc, "impactRadius", 0., 1e4, 0.)?,
        floor: field(doc, "impactFloor", 0., 1e7, 0.)?,
        capacity: uint(doc, "cosmeticPieces", 0, 65_536, 800)?,
        effects: doc.get("effects").cloned(),
    })
}

// Opening geometry for joints across an authored mortar gap.
// The bonded patch is the overlap of the facing rectangles with the
// projections of every intervening solid removed. Integrate its area
// and first moment exactly over clipped strips, including overlapping
// projections and holes. Bounded by the source pieces.

fn interval(p: &Part, k: usize) -> [f64; 2] {
    [p.centre[k] - p.size[k] * 0.5, p.centre[k] + p.size[k] * 0.5]
}
fn overlap([a, b]: [f64; 2], [c, d]: [f64; 2]) -> [f64; 2] {
    [a.max(c), b.min(d)]
}
const EPS: f64 = 1.0e-8;

fn join_patch(
    parts: &[Part],
    a: &Part,
    b: &Part,
    k: usize,
    mut centre: V,
    original: f64,
) -> Option<(V, f64)> {
    let [hi, lo] = overlap(interval(a, k), interval(b, k));
    if hi <= lo + EPS {
        return Some((centre, original));
    }
    let (u, v) = ((k + 1) % 3, (k + 2) % 3);
    let x = overlap(interval(a, u), interval(b, u));
    let y = overlap(interval(a, v), interval(b, v));
    let mut edges = x.to_vec();
    let mut covers = vec![];
    for p in parts {
        if p.key == a.key || p.key == b.key {
            continue;
        }
        let d = overlap(interval(p, k), [lo, hi]);
        if d[1] - d[0] <= EPS {
            continue;
        }
        let px = overlap(interval(p, u), x);
        let py = overlap(interval(p, v), y);
        if px[1] - px[0] <= EPS || py[1] - py[0] <= EPS {
            continue;
        }
        if px == x && py == y {
            return None;
        }
        edges.extend(px);
        covers.push((px, py));
    }
    if covers.is_empty() {
        return Some((centre, original));
    }
    covers.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
    edges.sort_by(f64::total_cmp);
    edges.dedup();
    let (mut area, mut mx, mut my) = (0., 0., 0.);
    for span in edges.windows(2) {
        let width = span[1] - span[0];
        let mid = 0.5 * (span[1] + span[0]);
        let mut append = |bottom: f64, top: f64| {
            if bottom < top {
                let da = (top - bottom) * width;
                area += da;
                mx += da * mid;
                my += da * 0.5 * (top + bottom);
            }
        };
        let mut bottom = y[0];
        for (px, py) in &covers {
            if mid < px[0] || mid > px[1] {
                continue;
            }
            append(bottom, py[0]);
            bottom = bottom.max(py[1]);
        }
        append(bottom, y[1]);
    }
    if area < 1.0e-9 {
        return None;
    }
    centre[u] = mx / area;
    centre[v] = my / area;
    Some((centre, area))
}
