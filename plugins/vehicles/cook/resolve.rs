//! Expand editable source fields and resolve body-local transform hierarchy.
use super::*;

fn header(r: &Value, s: &Value) -> R<()> {
    if r["schema"].as_f64() != Some(1.) {
        return Err("schema must be version 1".into());
    }
    name(&r["body"], "body")?;
    object(&r["nodes"], "nodes")?;
    if !r["sweep"].is_boolean() {
        return Err("sweep needs a boolean".into());
    }
    let available = s["capabilities"].as_array().ok_or("Missing capabilities")?;
    for (i, feature) in r["required"]
        .as_array()
        .ok_or("required needs a list of capabilities")?
        .iter()
        .enumerate()
    {
        if !available.contains(feature) {
            return Err(format!("required/{i} is unavailable on this release"));
        }
    }
    for (key, lo, hi) in [
        ("mass", 0.001, 1e6),
        ("gravityScale", -100., 100.),
        ("rebound", 0., 5.),
        ("bumpStop", 0., 10.),
        ("steerLimit", 0., 1.25),
        ("speedFade", 0., 300.),
        ("ackermann", 0., 1.),
        ("wetLoss", 0., 1.),
        ("brakeTorque", 0., 5e5),
        ("parkTorque", 0., 5e5),
        ("steerRate", 0.01, 40.),
    ] {
        number(&r[key], key, lo, hi)?;
    }
    integer(&r["owner"], "owner", 1, 16777215)?;
    integer(&r["hold"], "hold", 0, 36000)?;
    if r["handling"] != "simulation" && r["handling"] != "arcade" {
        return Err("handling must be simulation or arcade".into());
    }
    for k in ["lateralAid", "yawAid"] {
        within(&r["arcade"], "arcade", k, 0., 1.)?;
    }
    within(&r["arcade"], "arcade", "topSpeed", 0.1, 500.)?;
    for (key, lo, hi) in [
        ("halfExtents", 0.001, 500.),
        ("centerOfMass", -1000., 1000.),
        ("wind", -1000., 1000.),
        ("aids", 0., 1.),
        ("aeroPoint", -500., 500.),
        ("normalArea", 0., 1000.),
    ] {
        vector::<3>(&r[key], key, lo, hi)?;
    }
    if !r["inertiaOrientation"].is_null() {
        if r["inertia"].is_null() {
            return Err("inertiaOrientation needs explicit inertia".into());
        }
        unit::<4>(&r["inertiaOrientation"], "inertiaOrientation")?;
    }
    if !r["inertia"].is_null() {
        let p = vector::<3>(&r["inertia"], "inertia", 1e-12, 1e13)?;
        if p.iter().any(|&x| x * 2. > p.iter().sum::<f64>()) {
            return Err("inertia violates the triangle inequalities".into());
        }
    }
    vector::<6>(&r["antiRoll"], "antiRoll", 0., 100000.)?;
    vector::<2>(&r["aero"], "aero", 0., 25.)?;
    Ok(())
}
fn common(part: &Value, path: &str, recipe: &Value) -> R<()> {
    within(part, path, "mass", 0., 1e6)?;
    within(part, path, "gain", -100., 100.)?;
    if n(part, "owner") != n(recipe, "owner") {
        return Err(format!("{path}/owner must equal assembly owner"));
    }
    for k in ["input", "vector"] {
        if let Some(v) = part.get(k) {
            name(v, &format!("{path}/{k}"))?;
        }
    }
    if let Some(a) = part.get("axis") {
        let direction = unit::<3>(a, &format!("{path}/axis"))?;
        if let Some(u) = part.get("up") {
            if dot(direction, unit(u, &format!("{path}/up"))?).abs() >= 0.999 {
                return Err(format!("{path}/up is parallel to the part axis"));
            }
        }
    }
    let vis = &part["visual"];
    if !vis.is_null() {
        let p = format!("{path}/visual");
        object(vis, &p)?;
        if let Some(at) = vis.get("at") {
            vector::<3>(at, &format!("{p}/at"), -500., 500.)?;
        }
        if let Some(q) = vis.get("rotation") {
            unit::<4>(q, &format!("{p}/rotation"))?;
        }
        if let Some(component) = vis.get("id") {
            name(component, &format!("{p}/id"))?;
        }
        if let Some(n) = vis.get("node").or_else(|| vis.get("socket")) {
            let key = text(n, &p)?;
            if recipe["nodes"].get(key).is_none() {
                return Err(format!("{p} references unknown node {key}"));
            }
        } else if vis.get("id").is_none() && vis.get("at").is_none() {
            return Err(format!("{p} needs a node, socket, id or at"));
        }
        if let Some(a) = vis.get("axis") {
            let v = if kind(part) == "wheel" {
                XYZ[0]
            } else if let Some(x) = part.get("axis") {
                unit(x, path)?
            } else {
                [0., 0., -1.]
            };
            if dot(v, unit(a, &format!("{p}/axis"))?).abs() <= 0.999 {
                return Err(format!("{p}/axis must align with the part"));
            }
        }
    }
    for (k, lo, hi) in [
        ("bump", 0., 5e5),
        ("grip", 0., 300.),
        ("longitudinal", 0.01, 300.),
        ("lateral", 0.01, 300.),
        ("brake", 0., 4.),
        ("parking", 0., 4.),
        ("powerScale", -1., 1.),
        ("bias", 1., 20.),
        ("capacity", 0., 50000.),
        ("engagement", 0., 1.),
        ("maxTorque", 0., 50000.),
        ("powerKW", 0., 5000.),
        ("rpmLimit", 100., 50000.),
        ("reduction", 0.1, 100.),
        ("efficiency", 0., 1.),
        ("idleRPM", 100., 10000.),
        ("redline", 200., 50000.),
        ("engineBrake", 0., 10000.),
        ("upRPM", 0., 50000.),
        ("downRPM", 0., 50000.),
        ("rise", 0., 1e5),
        ("rpm", 0., 1e5),
        ("freeSpeed", 0., 1e5),
        ("wash", 0., 1e5),
        ("stiffness", 0., 1e7),
        ("damping", 0., 1e7),
        ("cap", 0.001, 1e7),
        ("deflect", 0., 1.4),
        ("incidence", -1.4, 1.4),
        ("induced", 0., 10.),
    ] {
        if part.get(k).is_some() {
            within(part, path, k, lo, hi)?;
        }
    }
    Ok(())
}
pub fn expand(c: &Value, doc: &Value) -> R<Value> {
    let s = &c["schema"];
    let nil = json!({});
    let seed = if let Some(k) = doc.get("preset") {
        let k = text(k, "preset")?;
        c["presets"]
            .get(k)
            .ok_or_else(|| format!("Unknown preset {k}"))?
    } else {
        &nil
    };
    let mut result = s["base"].clone();
    for source in [seed, doc] {
        for (k, v) in object(source, "recipe")? {
            if k == "preset" || k == "parts" {
                continue;
            }
            if s["base"].get(k).is_none() {
                return Err(format!("{k} is not an assembly property"));
            }
            result[k] = v.clone();
        }
    }
    let mut aids = s["base"]["arcade"].clone();
    for (k, v) in object(&result["arcade"], "arcade")? {
        if aids.get(k).is_none() {
            return Err(format!("arcade/{k} is not an aid"));
        }
        aids[k] = v.clone();
    }
    result["arcade"] = aids;
    header(&result, s)?;
    let seed_parts = object(seed.get("parts").unwrap_or(&nil), "parts")?;
    let changes = object(doc.get("parts").unwrap_or(&nil), "parts")?;
    let mut ids = BTreeMap::new();
    let mut wheels = 0;
    let mut modules = 0;
    let names = seed_parts
        .keys()
        .chain(changes.keys())
        .collect::<BTreeSet<_>>();
    for key in names {
        let path = format!("parts/{key}");
        ident(key, 40, &path)?;
        if key == "body" {
            return Err("parts/body conflicts with the root".into());
        }
        let prev = seed_parts.get(key).unwrap_or(&nil);
        let patch = changes.get(key).unwrap_or(&nil);
        if patch.is_null() {
            continue;
        }
        object(patch, &path)?;
        let class = patch.get("type").unwrap_or(&prev["type"]);
        let t = text(class, &format!("{path}/type"))?;
        let defaults = s["types"]
            .get(t)
            .ok_or_else(|| format!("{path}/type {t} is unknown"))?;
        if t == "wheel" {
            wheels += 1;
        }
        if selected(t) {
            modules += 1;
        }
        if wheels > 12 || modules > 12 {
            return Err("parts permits up to 12 wheels and 12 active modules".into());
        }
        let mut part = s["mount"].clone();
        part["owner"] = result["owner"].clone();
        part["type"] = json!(t);
        part["id"] = json!((hash(key) & 0xFFFFFF).max(1));
        for (k, v) in object(defaults, t)? {
            part[k] = v.clone();
        }
        let previous = if prev["type"] == class.as_str().unwrap_or("") {
            prev
        } else {
            &nil
        };
        for src in [previous, patch] {
            for (k, v) in object(src, &path)? {
                if part.get(k).is_none() {
                    return Err(format!("{path}/{k} is not declared by {t}"));
                }
                part[k] = v.clone();
            }
        }
        let numeric = integer(&part["id"], &format!("{path}/id"), 1, 16777215)?;
        if let Some(other) = ids.insert(numeric, key) {
            return Err(format!("{path}/id collides with {other}"));
        }
        common(&part, &path, &result)?;
        result["parts"][key] = part;
    }
    Ok(result)
}
pub fn transforms(parts: &Obj) -> R<Poses> {
    let mut poses = Poses::new();
    // Iterative parent traversal keeps valid deep mount trees off the guest stack.
    for first in parts.keys() {
        if poses.contains_key(first) {
            continue;
        }
        let mut at = first.as_str();
        let mut stack = Vec::new();
        let mut seen = BTreeSet::new();
        while at != "body" && !poses.contains_key(at) {
            if !seen.insert(at) {
                return Err(format!("parts/{at}/parent creates a cycle"));
            }
            let row = parts
                .get(at)
                .ok_or_else(|| format!("Unknown mount parent {at}"))?;
            stack.push(at);
            at = text(&row["parent"], &format!("parts/{at}/parent"))?;
        }
        let mut frame = poses.get(at).copied().unwrap_or(Pose {
            at: ZERO,
            q: IDENTITY,
        });
        for k in stack.into_iter().rev() {
            let row = &parts[k];
            let offset: V = vector(&row["at"], &format!("parts/{k}/at"), -1e5, 1e5)?;
            let rotation: Q = unit(&row["rotation"], &format!("parts/{k}/rotation"))?;
            frame = Pose {
                at: add(frame.at, rotate(frame.q, offset)),
                q: mul(frame.q, rotation),
            };
            poses.insert(k.to_string(), frame);
        }
    }
    Ok(poses)
}

/// Each fully expanded field keeps its origin so a caller can distinguish a
/// project edit from an inherited preset value or the engine-facing defaults.
pub fn provenance(c: &Value, doc: &Value, recipe: &Value) -> R<Value> {
    let empty = Value::Null;
    let seed = doc["preset"]
        .as_str()
        .and_then(|s| c["presets"].get(s))
        .unwrap_or(&empty);
    let mut result = json!({});
    let origin = |key: &str, local: &Value, prior: &Value| {
        if local.get(key).is_some() {
            "project"
        } else if prior.get(key).is_some() {
            "preset"
        } else {
            "default"
        }
    };
    for key in object(recipe, "recipe")?.keys() {
        result[key] = json!(origin(key, doc, seed));
    }
    for (key, part) in object(&recipe["parts"], "parts")? {
        for field in object(part, "part")?.keys() {
            let path = format!("parts.{key}.{field}");
            result[path] = json!(origin(field, &doc["parts"][key], &seed["parts"][key]));
        }
    }
    Ok(result)
}
