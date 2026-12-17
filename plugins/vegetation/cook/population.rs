//! Compute exact pre-terrain work for the public populate.psy planner.
//! Keep terrain, candidate rejection and project edits in their original owners.
use super::*;

pub fn create(name: &str) -> Value {
    json!({"id":"survey","biome":name,"seed":171033,"bounds":[-28,-34,28,20],"cellM":28,"density":1,
        "rules":{"maxSlopeDeg":36,"roadClearanceM":0.55}})
}
pub fn edit_layer(doc: &mut Value, layer: &Value, book: &Value) -> ResultOf<()> {
    fields(layer, "layer", "name community fields")?;
    let name = key(&layer["name"], "layer.name")?;
    let community = key(
        layer.get("community").unwrap_or(&doc["biome"]),
        "layer.community",
    )?
    .to_owned();
    ensure(
        community == doc["biome"] || community == doc["blend"]["neighbour"],
        "layer.community",
        "community is not selected",
    )?;
    let patch = object(&layer["fields"], "layer.fields")?;
    ensure(
        !patch.is_empty() && !patch.contains_key("layer"),
        "layer.fields",
        "supply one or more layer properties",
    )?;
    if doc.get("book").is_none() {
        doc["book"] = book.clone()
    }
    let rows = doc
        .get_mut("book")
        .and_then(|v| v.get_mut("biomes"))
        .and_then(|v| v.get_mut(&community))
        .and_then(Value::as_array_mut)
        .ok_or_else(|| fail("book.biomes", "community is missing"))?;
    let row = rows
        .iter_mut()
        .find(|x| x["layer"] == name)
        .ok_or_else(|| fail("layer.name", "not present in selected biome"))?;
    // Species weights are a unit. Replace to support removing an unwanted species.
    if let Some(s) = patch.get("species") {
        row["species"] = s.clone()
    }
    merge(row, &layer["fields"], 0)
}
fn rules(r: &Value) -> ResultOf<()> {
    for (k, v) in object(r, "rules")? {
        let path = &format!("rules.{k}");
        match k.as_str() {
            "minSoil" | "minLight" => {
                number(v, path, 0., 1.)?;
            }
            "maxSlopeDeg" => {
                number(v, path, 0., 90.)?;
            }
            "maxWaterM" | "roadClearanceM" | "streamClearanceM" | "maxRoadM" | "maxShoreM" => {
                number(v, path, 0., 1e6)?;
            }
            "elevationM" => {
                pair(v, path, -1e5, 1e5)?;
            }
            _ => return Err(fail(path, "unknown placement constraint")),
        }
    }
    Ok(())
}
fn check_layer(row: &Value) -> ResultOf<()> {
    fields(
        row,
        "layer",
        "layer priority species densityHa spacingM age scale yawDeg leanDeg minLight cluster spreadM collider minSoil maxWaterM maxSlopeDeg roadClearanceM streamClearanceM maxRoadM maxShoreM",
    )?;
    number(&row["priority"], "layer.priority", -1000., 1000.)?;
    number(&row["densityHa"], "layer.densityHa", 0., 1e6)?;
    number(&row["spacingM"], "layer.spacingM", 0., 1e5)?;
    number(&row["spreadM"], "layer.spreadM", 0., 1e5)?;
    number(&row["minLight"], "layer.minLight", 0., 1.)?;
    pair(&row["age"], "layer.age", 0., 1.)?;
    pair(&row["scale"], "layer.scale", 0.001, 1000.)?;
    pair(&row["yawDeg"], "layer.yawDeg", -360., 360.)?;
    pair(&row["leanDeg"], "layer.leanDeg", -90., 90.)?;
    integer(&row["cluster"], "layer.cluster", 1, 8192)?;
    ensure(
        row["collider"].is_boolean(),
        "layer.collider",
        "expected a boolean",
    )?;
    for field in [
        "minSoil",
        "maxWaterM",
        "maxSlopeDeg",
        "roadClearanceM",
        "streamClearanceM",
        "maxRoadM",
        "maxShoreM",
    ] {
        if let Some(x) = row.get(field) {
            rules(&json!({(field):x}))?
        }
    }
    let weights = object(&row["species"], "layer.species")?;
    ensure(
        (1..=64).contains(&weights.len()),
        "layer.species",
        "choose 1..64 weighted species",
    )?;
    for (id, w) in weights {
        ensure(
            identifier(id),
            "layer.species",
            "invalid species identifier",
        )?;
        number(w, "layer.species.weight", 1e-8, 1e8)?;
    }
    Ok(())
}
fn paths(doc: &Value, name: &str) -> ResultOf<()> {
    if let Some(rows) = doc.get(name) {
        for row in array(rows, name, 0, 64)? {
            fields(row, name, "width points")?;
            number(&row["width"], "path.width", 0., 100000.)?;
            for p in array(&row["points"], "path.points", 2, 512)? {
                vector(p, "path.point", 2, -1e5, 1e5)?;
            }
        }
    }
    Ok(())
}
// The installed tool owns the site *description*. Membership, actual terrain
// and the neighbourhood graph still come from the public project planner.
fn rect(value: &Value, path: &str) -> ResultOf<()> {
    let b = vector(value, path, 4, -1e5, 1e5)?;
    ensure(
        b[2] > b[0] && b[3] > b[1],
        path,
        "expected increasing [x0,z0,x1,z1]",
    )
}
fn ring(value: &Value, path: &str) -> ResultOf<()> {
    let points = array(value, path, 3, 512)?;
    let mut area = 0.;
    let mut prev = vector(&points[points.len() - 1], path, 2, -1e5, 1e5)?;
    for v in points {
        let p = vector(v, path, 2, -1e5, 1e5)?;
        area += prev[0] * p[1] - p[0] * prev[1];
        prev = p;
    }
    ensure(area.abs() > 1e-9, path, "polygon has zero signed area")
}

fn sites(doc: &Value) -> ResultOf<Value> {
    let mut holes = 0;
    let mut masks = 0;
    let mut samples = 0;
    let mut exclusions = 0;
    if let Some(r) = doc.get("region") {
        fields(r, "region", "outer holes")?;
        if let Some(out) = r.get("outer") {
            ring(out, "region.outer")?;
        }
        if let Some(h) = r.get("holes") {
            for (i, v) in array(h, "region.holes", 0, 128)?.iter().enumerate() {
                ring(v, &format!("region.holes[{i}]"))?;
                holes += 1;
            }
        }
    }
    if let Some(es) = doc.get("exclusions") {
        for (i, e) in array(es, "exclusions", 0, 256)?.iter().enumerate() {
            let path = &format!("exclusions[{i}]");
            if let Some(c) = e.get("center") {
                fields(e, path, "center radiusM")?;
                vector(c, path, 2, -1e5, 1e5)?;
                number(&e["radiusM"], &format!("{path}.radiusM"), 0.001, 1e5)?;
            } else if let Some(r) = e.get("ring") {
                fields(e, path, "ring")?;
                ring(r, path)?;
            } else {
                fields(e, path, "bounds")?;
                rect(&e["bounds"], path)?;
            }
            exclusions += 1;
        }
    }
    if let Some(ms) = doc.get("masks") {
        for (i, m) in array(ms, "masks", 0, 128)?.iter().enumerate() {
            let path = &format!("masks[{i}]");
            fields(m, path, "kind bounds value grid")?;
            ensure(
                matches!(m["kind"].as_str(), Some("density" | "sunlight" | "soil")),
                path,
                "expected density, sunlight or soil",
            )?;
            rect(&m["bounds"], &format!("{path}.bounds"))?;
            if let Some(g) = m.get("grid") {
                ensure(m.get("value").is_none(), path, "choose grid or value")?;
                let rows = array(g, path, 1, 128)?;
                let width = array(&rows[0], path, 1, 128)?.len();
                for row in rows {
                    for v in array(row, path, width, width)? {
                        number(v, path, 0., 1.)?;
                    }
                }
                samples += width * rows.len();
            } else {
                number(&m["value"], &format!("{path}.value"), 0., 1.)?;
                samples += 1;
            }
            masks += 1;
        }
    }
    Ok(json!({"holes":holes,"masks":masks,"maskSamples":samples,"exclusions":exclusions}))
}

// Override keys are full stable candidate IDs. A partial edit updates one
// record atomically. A null record removes only that explicit override.
pub fn patch(doc: &mut Value, delta: &Value) -> ResultOf<()> {
    let mut rest = delta.clone();
    if let Some(changes) = rest.as_object_mut().and_then(|d| d.remove("overrides")) {
        if doc.get("overrides").is_none() {
            doc["overrides"] = json!({});
        }
        let table = doc["overrides"]
            .as_object_mut()
            .ok_or_else(|| fail("overrides", "expected an ID map"))?;
        for (key, v) in object(&changes, "overrides")? {
            ensure(
                key.split('/').count() == 5 && key.split('/').all(identifier),
                "overrides",
                "expected a population/cell/community/layer/slot ID",
            )?;
            if v.is_null() {
                table.remove(key);
            } else {
                table.insert(key.clone(), v.clone());
            }
        }
    }
    merge(doc, &rest, 0)
}
fn overrides(doc: &Value) -> ResultOf<BTreeSet<String>> {
    let mut all = BTreeSet::new();
    if let Some(v) = doc.get("overrides") {
        for (key, item) in object(v, "overrides")? {
            ensure(
                key.split('/').count() == 5 && key.split('/').all(identifier),
                "overrides",
                "expected a population/cell/community/layer/slot ID",
            )?;
            let path = &format!("overrides.{key}");
            fields(item, path, "at protect remove")?;
            if let Some(p) = item.get("at") {
                vector(p, path, 2, -1e5, 1e5)?;
            }
            for k in ["protect", "remove"] {
                if let Some(b) = item.get(k) {
                    ensure(b.is_boolean(), path, "protect and remove are booleans")?;
                }
            }
            let moved = item.get("at").is_some() || item["protect"] == true;
            ensure(
                moved != (item["remove"] == true),
                path,
                "choose move or protection, or a removal",
            )?;
            all.insert(key.clone());
        }
    }
    Ok(all)
}
fn propagation(doc: &Value) -> ResultOf<(u64, f64)> {
    let Some(spec) = doc.get("propagation") else {
        return Ok((0, 0.));
    };
    fields(spec, "propagation", "steps chance radiusM")?;
    let steps = integer(&spec["steps"], "propagation.steps", 0, 3)?;
    let chance = number(
        spec.get("chance").unwrap_or(&json!(0.5)),
        "propagation.chance",
        0.,
        1.,
    )?;
    if steps > 0 || spec.get("radiusM").is_some() {
        number(&spec["radiusM"], "propagation.radiusM", 0.001, 1e5)?;
    }
    Ok((steps, chance))
}
fn descendants(mut uid: String, seed: u64, spread: (u64, f64)) -> usize {
    let mut n = 0;
    for _ in 0..spread.0 {
        if Stream::new(&format!("{uid}/propagate/{seed}")).draw() > spread.1 {
            break;
        }
        uid.push('s');
        n += 1;
    }
    n
}

fn count(candidates: f64, key: &str) -> usize {
    (candidates + Stream::new(&format!("{key}/count")).draw()).floor() as usize
}
pub fn process(doc: &Value, catalog: &Value, method: &str, args: &Value) -> Reply {
    ensure(method != "sample", "sample", "requires a species recipe")?;
    if method == "compile" {
        fields(args, "args", "")?;
    }
    fields(
        doc,
        "source",
        "id biome seed bounds cellM density book rules blend roads streams landmarks reverseCells soil sunlight region exclusions masks overrides propagation candidateLimit",
    )?;
    let id = key(&doc["id"], "id")?;
    let seed = integer(&doc["seed"], "seed", 0, u32::MAX as u64)?;
    let bounds = vector(&doc["bounds"], "bounds", 4, -1e5, 1e5)?;
    let cell = number(doc.get("cellM").unwrap_or(&json!(40)), "cellM", 0.01, 1e5)?;
    let density = number(doc.get("density").unwrap_or(&json!(1)), "density", 0., 1e3)?;
    for k in ["soil", "sunlight"] {
        if let Some(v) = doc.get(k) {
            number(v, k, 0., 1.)?;
        }
    }
    if let Some(r) = doc.get("rules") {
        rules(r)?;
    }
    for s in ["roads", "streams"] {
        paths(doc, s)?;
    }
    let nx = ((bounds[2] - bounds[0]) / cell).ceil() as usize;
    let nz = ((bounds[3] - bounds[1]) / cell).ceil() as usize;
    ensure(
        (1..=256).contains(&nx.saturating_mul(nz)),
        "bounds",
        "expected ordered [x0,z0,x1,z1] spanning 1..256 cells",
    )?;
    let mut communities = vec![key(&doc["biome"], "biome")?];
    if let Some(blend) = doc.get("blend") {
        fields(blend, "blend", "axis atM widthM neighbour")?;
        let name = key(&blend["neighbour"], "blend.neighbour")?;
        communities.push(name);
        ensure(
            matches!(blend["axis"].as_str(), Some("x" | "z")),
            "blend.axis",
            "expected x or z",
        )?;
        number(&blend["atM"], "blend.atM", -1e5, 1e5)?;
        number(&blend["widthM"], "blend.widthM", 0.01, 1e5)?;
    }
    let book = doc.get("book").unwrap_or(catalog);
    fields(book, "book", "version layers biomes")?;
    ensure(
        book["version"] == 1,
        "book.version",
        "expected biome book 1",
    )?;
    let mut names = BTreeSet::<String>::new();
    let mut layers = Vec::new();
    let mut labels = BTreeSet::new();
    for (j, name) in communities.iter().enumerate() {
        let rows = array(&book["biomes"][name], "book.biomes", 1, 12)?;
        for spec in rows {
            let label = key(&spec["layer"], "layer")?;
            ensure(
                labels.insert((j, label.to_string())),
                "layer",
                "duplicate layer would reuse placement IDs",
            )?;
            let mut layer = book["layers"][label].clone();
            object(&layer, "book.layers")?;
            for (k, v) in object(spec, "layer")? {
                layer[k] = v.clone();
            }
            check_layer(&layer)?;
            names.extend(layer["species"].as_object().unwrap().keys().cloned());
            layers.push((j, label, layer));
        }
    }
    let site = sites(doc)?;
    let mut unmatched = overrides(doc)?;
    let edits = unmatched.len();
    let limit = integer(
        doc.get("candidateLimit").unwrap_or(&json!(4200)),
        "candidateLimit",
        1,
        4200,
    )? as usize;
    let spread = propagation(doc)?;
    let can_seed =
        |community: usize| spread.0 > 0 && labels.contains(&(community, "understory".to_string()));
    let mut propagated = 0usize;
    let mut landmarks = BTreeSet::new();
    if let Some(rows) = doc.get("landmarks") {
        for row in array(rows, "landmarks", 0, 128)? {
            fields(row, "landmark", "at key species layer scale age yaw")?;
            ensure(
                landmarks.insert(key(&row["key"], "landmark.key")?),
                "landmark.key",
                "duplicate stable key",
            )?;
            let label = key(&row["layer"], "landmark.layer")?;
            ensure(
                layers.iter().any(|(_, x, _)| *x == label),
                "landmark.layer",
                "missing layer",
            )?;
            if label == "canopy" {
                let entry = layers.iter().find(|(_, x, _)| *x == label).unwrap();
                if can_seed(entry.0) {
                    propagated += descendants(
                        format!("{id}/landmark/{}", row["key"].as_str().unwrap()),
                        seed,
                        spread,
                    );
                }
            }
            vector(&row["at"], "landmark.at", 2, -1e5, 1e5)?;
            for (k, a, b) in [("age", 0., 1.), ("scale", 0.001, 1e3), ("yaw", -360., 360.)] {
                if let Some(x) = row.get(k) {
                    number(x, &format!("landmark.{k}"), a, b)?;
                }
            }
            names.insert(key(&row["species"], "landmark.species")?.to_owned());
        }
    }
    let mut cells = (0..nx)
        .flat_map(|x| (0..nz).map(move |z| (x, z)))
        .collect::<Vec<_>>();
    if let Some(v) = doc.get("reverseCells") {
        ensure(v.is_boolean(), "reverseCells", "expected a boolean")?;
        if v == true {
            cells.reverse()
        }
    }
    let mut centres = 0usize;
    let mut candidates = landmarks.len();
    let mut work = Vec::new();
    let mut totals = vec![0usize; layers.len()];
    for (i, j) in &cells {
        let x = bounds[0] + (*i as f64) * cell;
        let z = bounds[1] + (*j as f64) * cell;
        let mx = (x + cell).min(bounds[2]);
        let mz = (z + cell).min(bounds[3]);
        for (li, (community, label, s)) in layers.iter().enumerate() {
            let key = format!("{id}/{i}.{j}/{community}/{label}");
            let wanted = count(
                (mx - x) * (mz - z) * s["densityHa"].as_f64().unwrap() * density / 1e4,
                &key,
            );
            if wanted == 0 {
                continue;
            }
            ensure(
                wanted <= 8192,
                &key,
                "placement count exceeds 8192 in this cell and layer",
            )?;
            let cluster = s["cluster"].as_u64().unwrap() as usize;
            let n = wanted.div_ceil(cluster);
            ensure(
                n <= 2048,
                &key,
                "more than 2048 scatter centres in this cell and layer",
            )?;
            candidates += wanted;
            ensure(
                candidates <= 4200,
                "candidates",
                "exceeds 4200 including landmarks, reduce density or bounds",
            )?;
            let seeds = *label == "canopy" && can_seed(*community);
            if seeds || !unmatched.is_empty() {
                for slot in 0..wanted {
                    let uid = format!("{key}/{slot}");
                    let removed =
                        unmatched.remove(&uid) && doc["overrides"][&uid]["remove"] == true;
                    if seeds && !removed {
                        propagated += descendants(uid, seed, spread);
                    }
                }
            }
            centres += n;
            totals[li] += wanted;
            let item = json!({"state":{"seed":seed,"stream":format!("v{:x}",hash(&key))},"bounds":[x,z,mx,mz],"count":n,"attempts":1});
            work.push((
                item,
                json!({"key":key,"layerIndex":li,"cluster":cluster,"wanted":wanted}),
                n,
            ));
        }
    }
    candidates += propagated;
    ensure(
        candidates <= limit,
        "candidates",
        &format!(
            "{candidates} exceed limit {limit} including landmarks and {propagated} descendants"
        ),
    )?;
    let mut batches = Vec::new();
    let mut start = 0;
    while start < work.len() {
        let mut n = 0;
        let mut items = Vec::new();
        let mut records = Vec::new();
        while start < work.len() && items.len() < 64 && n + work[start].2 <= 2048 {
            let (item, info, count) = &work[start];
            items.push(item);
            records.push(info);
            n += count;
            start += 1;
        }
        batches
            .push(json!({"args":{"items":items,"slice":{"offset":0,"limit":n}},"records":records}));
    }
    let mut files = Vec::new();
    if method == "compile" {
        files.push(pack("scatter",&json!({"operation":"geometry.scatter","batches":batches,"layerOrder":layers.iter().map(|(j,label,_)|json!([j,label])).collect::<Vec<_>>()}))?);
    }
    let report = json!({"kind":"population","id":id,"communities":communities,"requiredSpecies":names,
   "cells":cells.len(),"layers":layers.len(),"candidates":candidates,"byLayer":totals,"landmarks":landmarks.len(),
   "propagated":propagated,"candidateLimit":limit,"siteInputs":site,
   "overrideEdits":edits,"unmatchedCount":unmatched.len(),"unmatched":unmatched.iter().take(32).collect::<Vec<_>>(),
   "scatterCentres":centres,"batches":batches.len(),"readyFor":if unmatched.is_empty(){"Population.preview"}else{"review unmatched overrides"},
   "scope":"Counts include landmarks and propagated children. byLayer counts base scatter only. Terrain, competition and exclusions run in the planner. Supply the project revision for each scatter call. No assets or placement approvals implied."});
    Ok((report, files))
}
