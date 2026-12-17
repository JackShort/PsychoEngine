//! Cook directional material coefficients and named, weighted attachments.
use super::*;
use mesh::Mesh;
use panels::Pattern;

pub(super) fn material(p: &Pattern, m: &Mesh, doc: &Value) -> ResultOf<(Value, Value)> {
    let palette = parse(PRESETS.as_bytes(), "materials")?;
    let preset = name(&p.material["preset"], "material.preset")?;
    let mut chosen = palette
        .get(preset)
        .ok_or_else(|| format!("material.preset: unknown preset {preset}"))?
        .clone();
    for (k, v) in object(&p.material, "material")? {
        if k == "preset" {
            continue;
        }
        if !MATERIAL.iter().any(|(name, _, _)| k == name) {
            return problem(&format!("material.{k}"), "unknown property");
        }
        chosen[k] = v.clone();
    }
    let n = m.xyz.len();
    let e = m.links.len();
    let h = m.hinges.len();
    let mut data = BTreeMap::new();
    for (property, min, max) in MATERIAL {
        let value = scalar(&chosen[property], property, min, max)?;
        let size = match property {
            "weft" | "warp" | "shear" | "grain" => e,
            "bend" => h,
            _ => n,
        };
        data.insert(property, vec![value; size]);
    }
    let mut regions = vec![0; n];
    let mut group = vec![0; e];
    let mut overlap = 0;
    for (name, selection) in &m.groups {
        let token = stable(name)?;
        for &i in selection.keys() {
            if regions[i] == 0 {
                regions[i] = token;
            } else {
                overlap += 1;
            }
        }
    }
    for (name, selected) in &m.edge_groups {
        let token = stable(name)?;
        for &j in selected {
            if group[j] != 0 {
                return problem(name, "an edge belongs to two material groups");
            }
            group[j] = token;
        }
    }
    let mut written = BTreeSet::new();
    let mut maps = Vec::new();
    let empty = json!([]);
    for entry in array(doc.get("maps").unwrap_or(&empty), "maps", 0, 64)? {
        fields(
            entry,
            "maps",
            &["property", "value", "group", "edgeGroup", "overwrite"],
        )?;
        let property = name(&entry["property"], "maps.property")?;
        let &(_, min, max) = MATERIAL
            .iter()
            .find(|(k, _, _)| *k == property)
            .ok_or("maps.property: unsupported property")?;
        let value = scalar(&entry["value"], "maps.value", min, max)?;
        let replace = entry
            .get("overwrite")
            .map(|v| flag(v, "overwrite"))
            .transpose()?
            .unwrap_or(false);
        let line = matches!(property, "weft" | "warp" | "shear" | "grain");
        let mut affected = Vec::new();
        match (entry.get("group"), entry.get("edgeGroup")) {
            (Some(label), None) => {
                let group = name(label, "maps.group")?;
                let weights = m
                    .groups
                    .get(group)
                    .ok_or_else(|| format!("maps.group: missing {group}"))?;
                if line || property == "bend" {
                    for j in 0..if line { e } else { h } {
                        let (a, b) = if line {
                            (m.links[j][0], m.links[j][1])
                        } else {
                            (m.hinges[j][0], m.hinges[j][1])
                        };
                        if let (Some(&wa), Some(&wb)) = (weights.get(&a), weights.get(&b)) {
                            affected.push((j, wa.min(wb)));
                        }
                    }
                } else {
                    affected.extend(weights.iter().map(|(&i, &w)| (i, w)));
                }
            }
            (None, Some(label)) if line || property == "bend" => {
                let group = name(label, "maps.edgeGroup")?;
                let targets = m
                    .edge_groups
                    .get(group)
                    .ok_or_else(|| format!("maps.edgeGroup: missing {group}"))?;
                for &j in targets {
                    if line {
                        affected.push((j, 1.));
                    } else if let Some(bend) = m
                        .hinges
                        .iter()
                        .position(|[a, b, _, _]| [(*a).min(*b), (*a).max(*b)] == m.links[j])
                    {
                        affected.push((bend, 1.));
                    }
                }
            }
            _ => return problem("maps", "choose one compatible group or edgeGroup"),
        }
        if affected.is_empty() {
            return problem(property, "map selected no matching nodes or constraints");
        }
        let values = data.get_mut(property).unwrap();
        for &(i, w) in &affected {
            if !written.insert((property, i)) && !replace {
                return problem(property, "overlapping maps, set overwrite explicitly");
            }
            values[i] = values[i] * (1. - w) + value * w;
        }
        maps.push(json!({"property":property,"affected":affected.len()}));
    }
    let mut mass = vec![0.; n];
    for (face, area) in m.faces.iter().zip(&m.areas) {
        for &i in face {
            mass[i] += area * data["density"][i] / 3.;
        }
    }
    if mass.iter().any(|v| !(1e-10..=1e6).contains(v)) {
        return problem("material.mass", "per-node mass outside the guest range");
    }
    let total = mass.iter().sum::<f64>();
    let center = m
        .xyz
        .iter()
        .zip(&mass)
        .fold([0.; 3], |c, (&v, &kg)| add(c, mul(v, kg / total)));
    let fabric = (0..n)
        .map(|i| {
            [
                data["density"][i],
                data["thickness"][i],
                data["friction"][i],
                data["damping"][i],
            ]
        })
        .collect();
    let coefficients = (0..e)
        .map(|i| [data["weft"][i], data["warp"][i], data["shear"][i], 0.])
        .collect();
    let grain = data["grain"]
        .iter()
        .map(|d| [d.to_radians().cos(), d.to_radians().sin()])
        .collect();
    let record = json!({"fabric":pad(fabric,96,[0.;4]),"mass":pad(mass,96,0.),
        "compliance":pad(coefficients,256,[0.;4]),"bend":pad(data.remove("bend").unwrap(),224,0.),
        "grain":pad(grain,256,[1.,0.]),"region":pad(regions,96,0),"edgeGroup":pad(group,256,0)});
    let facts = json!({"preset":preset,"properties":chosen,"massKg":total,"centreLocalM":center,
                    "maps":maps,"overlappingRegionSelections":overlap});
    Ok((record, facts))
}

fn fingerprint(raw: &Value) -> ResultOf<Vec<u32>> {
    let value = name(raw, "rig.meshId")?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return problem(
            "rig.meshId",
            "expected a 64-digit hexadecimal mesh identity",
        );
    }
    let mut words = Vec::new();
    for k in 0..8 {
        let n = u32::from_str_radix(&value[8 * k..8 * k + 8], 16).map_err(|e| e.to_string())?;
        words.push(n.swap_bytes());
    }
    if !words.iter().any(|v| *v != 0) {
        return problem("rig.meshId", "zero is reserved");
    }
    Ok(words)
}

pub(super) fn anchors(p: &Pattern, m: &mut Mesh, doc: &Value) -> ResultOf<Value> {
    let mut ids = BTreeMap::new();
    let mut slots = vec![0usize; 96];
    let mut targets = vec![Value::Null; 16];
    let mut numbers = vec![0u32; 16];
    let mut spaces = vec![0usize; 16];
    let mut nodes = vec![0usize; 16];
    let mut modes = vec![0usize; 16];
    let mut automatic = vec![false; 16];
    let mut params = vec![[0.; 4]; 16];
    let mut normal = vec![[0., 0., 1.]; 96];
    let mut local = vec![[0.; 3]; 96];
    let mut weights = vec![0.; 96];
    let mut parts = vec![0; 16];
    let mut assets = vec![0; 16];
    let mut words = vec![0u32; 128];
    let mut animated = false;
    let entries = array(&p.attachments, "attachments", 0, 16)?;
    let rig = &doc["rig"];
    if doc.get("rig").is_some() {
        object(rig, "rig")?;
        for (key, expected) in [("stale", false), ("bound", true)] {
            if let Some(v) = rig.get(key) {
                if flag(v, key)? != expected {
                    return problem(
                        "rig",
                        "renew the stale or unbound placement before attaching",
                    );
                }
            }
        }
    }
    let mut labels = vec![""; m.xyz.len()];
    for (id, &i) in &m.index {
        labels[i] = id;
    }
    for (k, item) in entries.iter().enumerate() {
        fields(
            item,
            "attachment",
            &[
                "id",
                "vertices",
                "group",
                "target",
                "local",
                "world",
                "bone",
                "socket",
                "mode",
                "transform",
                "weight",
                "transfer",
                "compliance",
                "maxDistance",
                "radius",
                "offset",
                "normal",
                "partKey",
            ],
        )?;
        let id = name(&item["id"], "attachment.id")?;
        numbers[k] = allocate(&mut ids, id)?;
        if let Some(target) = item.get("target").filter(|v| !v.is_null()) {
            targets[k] = json!(name(target, id)?);
        }
        let spaces_set = ["world", "socket", "bone"]
            .iter()
            .filter(|&&label| item.get(label).is_some())
            .count();
        if spaces_set > 1 {
            return problem(id, "choose one attachment space");
        }
        let space = if item.get("world").is_some() {
            1
        } else if item.get("socket").is_some() {
            2
        } else if item.get("bone").is_some() {
            3
        } else {
            0
        };
        spaces[k] = space;
        if space == 1 && !targets[k].is_null() {
            return problem(id, "world attachment has no target");
        }
        let manual = item.get("local");
        let transform = item.get("transform");
        if let Some(t) = transform {
            fields(t, id, &["offset", "orientation"])?;
        }
        if (manual.is_some() && transform.is_some())
            || (space == 1 && (manual.is_some() || transform.is_some()))
        {
            return problem(id, "choose a single attachment coordinate source");
        }
        if space < 2 && item.get("partKey").is_some() {
            return problem(id, "partKey needs a joint");
        }
        if space >= 2 {
            let key = if space == 2 { "socket" } else { "bone" };
            let label = name(&item[key], id)?;
            if rig.is_null() || manual.is_none() && transform.is_none() {
                return problem(
                    id,
                    "skeletal anchors require an inspected rig and bind coordinates",
                );
            }
            if targets[k].is_null() || rig.get("entity").is_some_and(|v| v != &targets[k]) {
                return problem(id, "target must match the inspected actor");
            }
            if let (Some(pin), Some(actor)) = (item.get("partKey"), rig.get("partKey")) {
                if pin != actor {
                    return problem(id, "partKey differs from inspected placement");
                }
            }
            nodes[k] = uint(
                &rig[key][label]["poseKey"],
                "rig.poseKey",
                0,
                u32::MAX as usize,
            )?;
            parts[k] = uint(
                item.get("partKey").unwrap_or(&rig["partKey"]),
                "rig.partKey",
                1,
                u32::MAX as usize,
            )?;
            assets[k] = uint(&rig["assetKey"], "rig.assetKey", 1, u32::MAX as usize)?;
            words[8 * k..8 * k + 8].copy_from_slice(&fingerprint(&rig["meshId"])?);
            animated = true;
        }
        let mode = option(item, "mode", "pin")?;
        modes[k] = ["pin", "tether", "drive", "backstop", "maxDistance"]
            .iter()
            .position(|&x| x == mode)
            .ok_or_else(|| format!("{id}: unsupported attachment mode"))?;
        automatic[k] = match option(item, "transfer", "none")? {
            "auto" if targets[k].is_null() && space == 0 && p.solver["authority"] != false => true,
            "script" | "none" => false,
            _ => return problem(id, "automatic transfer requires the authoritative owner"),
        };
        params[k] = [
            numeric(item, "compliance", 0., 0., 25.)?,
            numeric(item, "maxDistance", 0., 0., 10000.)?,
            numeric(item, "radius", 0., 0., 10000.)?,
            numeric(item, "offset", 0., -10000., 10000.)?,
        ];
        let mut direction = item
            .get("normal")
            .map(|v| point(v, id))
            .transpose()?
            .unwrap_or([0., 0., 1.]);
        let len = length(direction);
        if len < 1e-9 {
            return problem(id, "zero-length attachment normal");
        }
        direction = mul(direction, 1. / len);
        let selected = match (item.get("group"), item.get("vertices")) {
            (Some(g), None) => m
                .groups
                .get(name(g, id)?)
                .ok_or_else(|| format!("{id}: missing group"))?
                .clone(),
            (None, Some(v)) => mesh::weights(&m.index, v, id)?,
            _ => return problem(id, "select one group or a list of vertex IDs"),
        };
        let weight = numeric(item, "weight", 1., 0., 1.)?;
        let t = transform
            .filter(|v| v.as_object().is_some_and(|obj| !obj.is_empty()))
            .unwrap_or(&p.fabric);
        let q = rotation(t.get("orientation"))?;
        let origin = t
            .get("offset")
            .map(|v| point(v, id))
            .transpose()?
            .unwrap_or([0.; 3]);
        let supplied = manual.or_else(|| item.get("world"));
        for (i, w) in selected {
            if slots[i] != 0 {
                return problem(id, format!("node {} already has an attachment", labels[i]));
            }
            slots[i] = k + 1;
            weights[i] = weight * w;
            normal[i] = direction;
            local[i] = match supplied {
                Some(v) if v.is_object() => point(&v[labels[i]], id)?,
                Some(v) => point(v, id)?,
                None => add(rotate(m.xyz[i], q), origin),
            };
        }
    }
    if doc.get("rig").is_some() && !animated {
        return problem(
            "rig",
            "an inspected rig requires at least one matching bone or socket",
        );
    }
    m.names["attachments"] = json!(ids);
    let mut record = json!({"count":entries.len(),"ids":numbers,"targets":targets,"spaces":spaces,"nodes":nodes,
        "modes":modes,"auto":automatic,"params":params,"slots":slots,"local":local,"normal":normal,"weight":weights});
    if animated {
        record["parts"] = json!(parts);
        record["assets"] = json!(assets);
        record["meshWords"] = json!(words);
    }
    Ok(record)
}
