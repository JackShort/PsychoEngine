use super::*;
use std::sync::OnceLock;

pub fn presets() -> &'static Value {
    static BOOK: OnceLock<Value> = OnceLock::new();
    BOOK.get_or_init(|| serde_json::from_str(include_str!("../../author/materials.json")).unwrap())
}
pub fn resolve(name: &str, properties: Option<&Value>) -> Result<Value> {
    let book = presets();
    let mut item = book
        .get(name)
        .cloned()
        .ok_or_else(|| format!("unknown material {name}"))?;
    if let Some(custom) = properties {
        let rules = [
            ("density", 0.001, 1e5),
            ("friction", 0., 4.),
            ("restitution", 0., 1.),
            ("brittleness", 0., 1.),
            ("resistance", 0.00001, 1e4),
            ("retention", 0., 1.),
        ];
        let fields = custom.as_object().ok_or("properties expects a map")?;
        for (k, v) in fields {
            if k == "interior" {
                item[k] = json!(id(v, "properties.interior")?);
                continue;
            }
            if k == "cosmetic" {
                check_keys(v, &["style", "count"], "properties.cosmetic")?;
                require(v.get("count").is_some(), "Expected cosmetic.count")?;
                let count = uint(v, "count", 0, 1024, 0)?;
                let style = v["style"].as_str().ok_or("Expected cosmetic.style")?;
                require(
                    presentation::STYLES.contains(&style),
                    "Unknown cosmetic.style",
                )?;
                item[k] = json!({"style":style,"count":count});
                continue;
            }
            let (_, lo, hi) = rules
                .iter()
                .find(|(n, _, _)| *n == k)
                .ok_or_else(|| format!("Unsupported override {k}"))?;
            item[k] = json!(number(v, k, *lo, *hi)?);
        }
    }
    Ok(item)
}

pub fn preset(name: &str) -> Result<Value> {
    let piece = |id: &str, centre: V, size: V| json!({"id":id,"centre":centre,"size":size});
    let mut source = json!({"version":1,"id":name,"material":"brick","groups":{},"anchors":[]});
    match name {
        "lintel" => {
            source["pieces"] = json!([
                piece("foot", [-1., 1.9, 0.], [1., 0.7, 0.4]),
                piece("middle", [0., 1.9, 0.], [1., 0.7, 0.4]),
                piece("tip", [1., 1.9, 0.], [1., 0.7, 0.4])
            ]);
            source["groups"] = json!({"east":["middle","tip"]});
            source["anchors"] = json!(["foot"]);
        }
        "wall" => {
            let mut pieces = Vec::new();
            for j in 0..3 {
                for i in 0..3 {
                    pieces.push(piece(
                        &format!("row{j}block{i}"),
                        [i as f64 - 1., j as f64 * 0.5 + 0.25, 0.],
                        [1., 0.5, 0.43],
                    ));
                }
            }
            source["pieces"] = Value::Array(pieces);
            source["anchors"] = json!(["row0block0", "row0block1", "row0block2"]);
        }
        "rail" => {
            source["material"] = json!("wood");
            source["pieces"] = json!([
                piece("post", [-1., 0.7, 0.], [0.18, 1.4, 0.24]),
                piece("beam", [0., 1.24, 0.], [1.82, 0.22, 0.14]),
                piece("end", [1., 0.7, 0.], [0.18, 1.4, 0.24])
            ]);
            source["anchors"] = json!(["post", "end"]);
        }
        "free" => {
            source["material"] = json!("metal");
            source["free"] = json!(true);
            source["spin"] = json!([0.1, 0.6, -0.3]);
            source["pieces"] = json!([
                piece("core", [0., 2., 0.], [0.6, 0.6, 0.6]),
                piece("cap", [0.55, 2.15, 0.1], [0.5, 0.2, 0.2]),
                piece("brace", [0.15, 2.45, 0.1], [0.1, 0.3, 0.35])
            ]);
        }
        _ => return Err("Use lintel, wall, rail or free".into()),
    }
    Ok(source)
}

// The public transports differ in spelling (0, -0.0 and 0e0) and JS
// serializes exact integer-valued floats as integers. Give one authored
// quantity one identity across file, Psychoscript and CLI submissions.
pub(super) fn canonicalize(value: &mut Value) {
    match value {
        Value::Array(a) => a.iter_mut().for_each(canonicalize),
        Value::Object(m) => m.values_mut().for_each(canonicalize),
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64() {
                if x.abs() <= 9_007_199_254_740_991.0 && x.trunc() == x {
                    *n = (x as i64).into()
                }
            }
        }
        _ => (),
    }
}

pub fn request(method: &str, args: &Value, files: &Files) -> Result<Value> {
    require(
        files.keys().all(|key| key == "source"),
        "One source input is supported",
    )?;
    let mut fields = vec!["preset", "source", "expected"];
    match method {
        "edit" => fields.push("ops"),
        "fracture" => fields.extend(["region", "axis", "weights", "gap"]),
        "inspect" => fields.push("part"),
        "connections" => fields.push("failed"),
        _ => (),
    }
    check_keys(args, &fields, "args")?;
    require(
        [
            files.contains_key("source"),
            args.get("source").is_some(),
            args.get("preset").is_some(),
        ]
        .iter()
        .filter(|v| **v)
        .count()
            <= 1,
        "Provide a source file, source argument or preset",
    )?;
    let mut doc = if let Some(data) = files.get("source") {
        require(data.len() <= MAX_SOURCE, "Source document exceeds 64 MiB")?;
        serde_json::from_slice(data).map_err(|e| format!("Invalid source JSON {e}"))?
    } else if let Some(v) = args.get("source") {
        v.clone()
    } else {
        let label = match args.get("preset") {
            None => "lintel",
            Some(v) => v.as_str().ok_or("preset expects a string")?,
        };
        preset(label)?
    };
    canonicalize(&mut doc);
    if let Some(h) = args.get("expected") {
        require(*h == digest(&doc), "Stale canonical source digest")?
    }
    if method == "edit" {
        for action in array(&args["ops"], "ops", 1, 4096)? {
            let mut step = action.clone();
            canonicalize(&mut step);
            patch(&mut doc, &step)?;
        }
    }
    if method == "fracture" {
        recipe::read(&doc)?;
        fracture(&mut doc, args)?;
        canonicalize(&mut doc);
    }
    require(
        bytes(&doc).len() <= MAX_SOURCE,
        "Source document exceeds 64 MiB",
    )?;
    Ok(doc)
}

fn patch(doc: &mut Value, action: &Value) -> Result<()> {
    check_keys(action, &["op", "path", "value"], "operation")?;
    let op = action["op"].as_str().ok_or("Missing op")?;
    require(
        matches!(op, "test" | "replace" | "add" | "remove"),
        "Unknown edit operation",
    )?;
    let path = action["path"]
        .as_str()
        .ok_or("Provide a pointer to the target")?;
    require(
        path.len() <= 1024 && !path.contains('~'),
        "Use simple, unescaped assembly field names",
    )?;
    let (parent, field) = path.rsplit_once('/').ok_or("Use JSON Pointer syntax")?;
    let target = doc
        .pointer_mut(parent)
        .ok_or_else(|| format!("Missing parent {parent}"))?;
    require(
        (op == "remove") == action.get("value").is_none(),
        "Only remove omits the value",
    )?;
    let value = &action["value"];
    let bad = || format!("Cannot {op} at {path}");
    if let Some(list) = target.as_array_mut() {
        let i = if field == "-" && op == "add" {
            list.len()
        } else {
            let pos = field.parse::<usize>().map_err(|_| bad())?;
            require(pos.to_string() == field, "Invalid list index")?;
            pos
        };
        match op {
            "test" if list.get(i) == Some(value) => (),
            "add" if i <= list.len() => list.insert(i, value.clone()),
            "replace" if i < list.len() => list[i] = value.clone(),
            "remove" if i < list.len() => {
                list.remove(i);
            }
            _ => return Err(bad()),
        }
    } else if let Some(map) = target.as_object_mut() {
        match op {
            "test" if map.get(field) == Some(value) => (),
            "remove" if map.contains_key(field) => {
                map.remove(field);
            }
            "replace" if map.contains_key(field) => {
                map.insert(field.to_owned(), value.clone());
            }
            "add" => {
                map.insert(field.to_owned(), value.clone());
            }
            _ => return Err(bad()),
        }
    } else {
        return Err(bad());
    }
    Ok(())
}

fn fracture(doc: &mut Value, args: &Value) -> Result<()> {
    let name = id(&args["region"], "region")?;
    let axis = uint(args, "axis", 0, 2, 0)? as usize;
    let weights = array(&args["weights"], "weights", 2, MAX_PARTS)?
        .iter()
        .map(|x| number(x, "weight", 1e-4, 1e5))
        .collect::<Result<Vec<f64>>>()?;
    let gap = field(args, "gap", 0., 0.25, 0.)?;
    let total = weights.iter().sum::<f64>();
    require(
        !optional(doc, "joins", MAX_BONDS)?
            .iter()
            .any(|j| j["first"] == name || j["second"] == name),
        "Reassign explicit joins to child IDs in an edit before splitting their member",
    )?;
    let list = doc["pieces"].as_array_mut().ok_or("Missing pieces")?;
    let pos = list
        .iter()
        .position(|x| x["id"] == name)
        .ok_or("Unknown region")?;
    let piece = list.remove(pos);
    require(
        list.len() + weights.len() <= MAX_PARTS,
        &format!("Fracture would exceed {MAX_PARTS} parts"),
    )?;
    let mut centre = vector(&piece["centre"], "centre", -1e4, 1e4)?;
    let mut size = vector(&piece["size"], "size", 0.002, 2000.)?;
    let mut u = centre[axis] - size[axis] * 0.5;
    let length = size[axis] - (weights.len() - 1) as f64 * gap;
    let mut members = vec![];
    for (i, w) in weights.into_iter().enumerate() {
        let mut item = piece.clone();
        let label = json!(format!("{name}.slab{i}"));
        size[axis] = length * w / total;
        require(
            size[axis] >= 0.002,
            "Gap or weights would leave a sliver below 2 mm",
        )?;
        centre[axis] = u + size[axis] * 0.5;
        u += size[axis] + gap;
        item["id"] = label.clone();
        item["centre"] = json!(centre);
        item["size"] = json!(size);
        members.push(label);
        list.insert(pos + i, item);
    }
    if let Some(groups) = doc["groups"].as_object_mut() {
        for names in groups.values_mut() {
            if let Some(v) = names.as_array_mut() {
                if let Some(i) = v.iter().position(|n| *n == name) {
                    v.splice(i..=i, members.clone());
                }
            }
        }
    }
    doc["groups"][name] = Value::Array(members);
    Ok(())
}
