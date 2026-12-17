//! Pure Cloth document authoring. No project writes, simulation imports or
//! implicit model reads. Compiled products use the ordinary component API.
use crate::host::{Files, Product, Reply};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[path = "bindings.rs"]
mod bindings;
#[path = "mesh_cook.rs"]
mod mesh;
#[path = "panels.rs"]
mod panels;

type ResultOf<T> = Result<T, String>;
type Object = Map<String, Value>;
type Point = [f64; 3];
const MAX_SOURCE: usize = 512 * 1024;
const PRESETS: &str = include_str!("presets.json");
const FIELDS: &str = include_str!("controls.json");
const METHODS: &str = include_str!("tools.json");
const MATERIAL: [(&str, f64, f64); 9] = [
    ("density", 0.01, 20.),
    ("thickness", 0.0001, 0.25),
    ("friction", 0., 1.),
    ("damping", 0., 50.),
    ("warp", 0., 25.),
    ("weft", 0., 25.),
    ("shear", 0., 25.),
    ("bend", 0., 25.),
    ("grain", -360., 360.),
];

fn problem<T>(field: &str, why: impl std::fmt::Display) -> ResultOf<T> {
    Err(format!("{field}: {why}"))
}
fn object<'a>(value: &'a Value, path: &str) -> ResultOf<&'a Object> {
    value
        .as_object()
        .ok_or_else(|| format!("{path}: expected an object"))
}
fn array<'a>(v: &'a Value, path: &str, lo: usize, hi: usize) -> ResultOf<&'a [Value]> {
    match v.as_array() {
        Some(a) if (lo..=hi).contains(&a.len()) => Ok(a),
        _ => problem(path, format!("expected {lo}..{hi} entries")),
    }
}
fn fields(v: &Value, path: &str, names: &[&str]) -> ResultOf<()> {
    for k in object(v, path)?.keys() {
        if !names.contains(&k.as_str()) {
            return problem(&format!("{path}.{k}"), "unknown field");
        }
    }
    Ok(())
}
fn name<'a>(v: &'a Value, path: &str) -> ResultOf<&'a str> {
    match v.as_str() {
        Some(s) if !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control) => {
            Ok(s)
        }
        _ => problem(path, "expected a nonempty label up to 128 UTF-8 bytes"),
    }
}
fn scalar(v: &Value, path: &str, lo: f64, hi: f64) -> ResultOf<f64> {
    match v.as_f64() {
        Some(n) if n.is_finite() && (lo..=hi).contains(&n) => Ok(n),
        _ => problem(path, format!("number outside {lo}..{hi}")),
    }
}
fn uint(v: &Value, path: &str, lo: usize, hi: usize) -> ResultOf<usize> {
    match v.as_u64() {
        Some(n) if n >= lo as u64 && n <= hi as u64 => Ok(n as usize),
        _ => problem(path, format!("integer outside {lo}..{hi}")),
    }
}
fn flag(v: &Value, path: &str) -> ResultOf<bool> {
    v.as_bool()
        .ok_or_else(|| format!("{path}: expected a boolean"))
}
fn numeric(v: &Value, key: &str, d: f64, lo: f64, hi: f64) -> ResultOf<f64> {
    v.get(key).map_or(Ok(d), |x| scalar(x, key, lo, hi))
}
fn integer(v: &Value, key: &str, d: usize, lo: usize, hi: usize) -> ResultOf<usize> {
    v.get(key).map_or(Ok(d), |x| uint(x, key, lo, hi))
}
fn option<'a>(v: &'a Value, key: &str, d: &'a str) -> ResultOf<&'a str> {
    v.get(key).map_or(Ok(d), |x| name(x, key))
}
fn vecn<const N: usize>(v: &Value, path: &str, lo: f64, hi: f64) -> ResultOf<[f64; N]> {
    let mut out = [0.; N];
    for (i, e) in array(v, path, N, N)?.iter().enumerate() {
        out[i] = scalar(e, path, lo, hi)?;
    }
    Ok(out)
}
fn point(v: &Value, path: &str) -> ResultOf<Point> {
    vecn(v, path, -10000., 10000.)
}
fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] - b[k])
}
fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] + b[k])
}
fn mul(v: Point, n: f64) -> Point {
    v.map(|x| x * n)
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(v: Point) -> f64 {
    dot(v, v).sqrt()
}
fn cross([a, b, c]: Point, [x, y, z]: Point) -> Point {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}
fn rotation(v: Option<&Value>) -> ResultOf<[f64; 4]> {
    let Some(q) = v else {
        return Ok([0., 0., 0., 1.]);
    };
    let q = vecn::<4>(q, "orientation", -1., 1.)?;
    if (q.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.).abs() >= 0.0001 {
        return problem("orientation", "expected a unit XYZW quaternion");
    }
    Ok(q)
}
fn rotate(v: Point, [x, y, z, w]: [f64; 4]) -> Point {
    let u = [x, y, z];
    let c = mul(cross(u, v), 2.);
    add(v, add(mul(c, w), cross(u, c)))
}
fn pad<T: Clone>(mut data: Vec<T>, n: usize, default: T) -> Vec<T> {
    debug_assert!(data.len() <= n);
    data.resize(n, default);
    data
}
fn stable(label: &str) -> ResultOf<u32> {
    let mut id = 2166136261u32;
    for &b in label.as_bytes() {
        id = (id ^ u32::from(b)).wrapping_mul(16777619);
    }
    if id == 0 {
        return problem(label, "name resolved to the reserved zero ID");
    }
    Ok(id)
}
fn allocate(ids: &mut BTreeMap<String, u32>, id: &str) -> ResultOf<u32> {
    let key = stable(id)?;
    if ids.values().any(|v| *v == key) {
        return problem(id, "repeated name or stable key collision");
    }
    ids.insert(id.into(), key);
    Ok(key)
}
fn encoded(value: &Value) -> ResultOf<Vec<u8>> {
    serde_json::to_vec(value).map_err(|e| e.to_string())
}
fn sha(value: &Value) -> ResultOf<String> {
    Ok(format!("{:x}", Sha256::digest(encoded(value)?)))
}
fn product(id: &str, value: &Value) -> ResultOf<Product> {
    Ok(Product::new(id, "application/json", encoded(value)?))
}
fn parse(s: &[u8], field: &str) -> ResultOf<Value> {
    if s.len() > MAX_SOURCE {
        return problem(field, "document exceeds 512 KiB");
    }
    serde_json::from_slice(s).map_err(|e| format!("{field}: {e}"))
}
fn merge(target: &mut Value, patch: &Value) {
    if let Value::Object(edits) = patch {
        if !target.is_object() {
            *target = json!({});
        }
        let map = target.as_object_mut().unwrap();
        for (k, v) in edits {
            if v.is_null() {
                map.remove(k);
            } else {
                merge(map.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
    } else {
        *target = patch.clone();
    }
}
fn document(method: &str, args: &Value, files: &Files) -> ResultOf<Value> {
    let creating = method == "create";
    let input = if creating { "mesh" } else { "source" };
    if files.len() > 1 || files.keys().any(|k| k != input) {
        return problem("files", format!("only {input} is accepted"));
    }
    let selected = files.get(input);
    if selected.is_some() && args.get(input).is_some() {
        return problem(input, "supply a file or inline object once");
    }
    if creating {
        let mut doc = args.clone();
        if let Some(bytes) = selected {
            doc["mesh"] = parse(bytes, "mesh")?;
        }
        if doc.get("schema").is_none() {
            doc["schema"] = json!(1);
        }
        if doc.get("preset").is_none() {
            doc["preset"] = if doc.get("mesh").is_some() {
                json!("mesh")
            } else {
                json!("banner")
            };
        }
        return Ok(doc);
    }
    let names: &[&str] = match method {
        "edit" => &["source", "patch", "expected"],
        "load" => &["source", "wind"],
        _ => &["source"],
    };
    fields(args, "args", names)?;
    let mut doc = if let Some(bytes) = selected {
        parse(bytes, "source")?
    } else {
        args.get("source")
            .ok_or("source: attach an editable Cloth document")?
            .clone()
    };
    object(&doc, "source")?;
    if doc["schema"] != 1 {
        return problem("schema", "expected Cloth document version 1");
    }
    if method == "edit" {
        if let Some(expected) = args.get("expected") {
            if expected.as_str() != Some(sha(&doc)?.as_str()) {
                return problem("expected", "source changed, inspect it again");
            }
        }
        let changes = object(&args["patch"], "patch")?;
        if changes.is_empty() || changes.contains_key("schema") {
            return problem("patch", "edit at least one field and keep schema fixed");
        }
        merge(&mut doc, &args["patch"]);
    }
    Ok(doc)
}

fn describe() -> ResultOf<Value> {
    let controls = parse(FIELDS.as_bytes(), "controls")?;
    let mut patterns = json!({});
    for preset in ["banner", "sheet", "cape", "curtain", "sail", "net"] {
        let schema = panels::build(&json!({"schema":1,"preset":preset}), &controls)?;
        let nodes = schema.mesh["positions"].as_array().unwrap().len();
        let columns = if preset == "sail" {
            schema.mesh["groups"]["yard"].as_array().unwrap().len() / 2 - 1
        } else {
            schema.mesh["groups"]["rail"].as_array().unwrap().len() - 1
        };
        let rows = nodes / ((columns + 1) * if preset == "sail" { 2 } else { 1 }) - 1;
        patterns[preset] = json!({"width":schema.fabric["width"],"height":schema.fabric["height"],
             "columns":columns,"rows":rows,"nodes":nodes,"triangles":schema.mesh["triangles"].as_array().unwrap().len(),
             "groups":schema.mesh["groups"],"edgeGroups":schema.mesh["edgeGroups"],
             "seams":schema.mesh["seams"],"attachments":schema.attachments,
             "fabric":schema.fabric,"solver":schema.solver,"material":schema.material});
    }
    let limits = Value::Object(
        MATERIAL
            .iter()
            .map(|(key, lo, hi)| (key.to_string(), json!({"min":lo,"max":hi})))
            .collect(),
    );
    Ok(json!({
        "version":1,"document":"Cloth recipe","methods":parse(METHODS.as_bytes(),"methods")?,
        "presets":["banner","sheet","cape","curtain","sail","net","mesh"],
        "fields":{
            "schema":"1","preset":"Select a named generator or use mesh for indexed input.",
            "shape":"width, height in metres and columns, rows in cells. The net has fixed holes. The sail counts columns per half and accepts camber, tension, breakLoad and duration.",
            "mesh":"positions, triangles, optional ids, uv, cornerUV, panels, faceIds, groups, edgeGroups and seams. Use zero-based triangle indices and named group members.",
            "attachments":"Replace defaults with an array selecting group or vertices. Each has id, optional target, weight, mode, compliance, maxDistance, radius, offset, normal and transfer. Choose local, transform, world or a bound socket or bone.",
            "material":"preset plus optional per-property overrides",
            "maps":"Bounded material overrides selecting a vertex group or edgeGroup by property and value.",
            "compact":"auto uses mini when possible. full and mini force that layout.",
            "rig":"entity, partKey, assetKey, meshId and a bone or socket dictionary of {poseKey} from plugin.animation.inspect.",
            "fabric":controls["Fabric"],"solver":controls["Surface"]
        },
        "patternDefaults":patterns,
        "shapeControls":{
            "size":{"width":[0.08,10],"height":[0.08,10]},
            "grid":{"columns":[1,47],"rows":[1,47],"note":"The net keeps a fixed topology. The sail uses columns per side. Capacity checks apply after generation."},
            "sail":{"camber":[-2,2],"tension":[0,1],"breakLoad":[0,50000],"duration":[1,65535]},
            "curtain":{"folds":[1,24],"depth":[0,2]},
            "cape":{"flare":[0,6],"trail":[-2,2]}
        },
        "anchorModes":["pin","drive","tether","maxDistance","backstop"],
        "transferModes":["none","script","auto"],
        "meshExample":{"positions":[[0,0,0],[0,-1,0],[1,0,0]],"triangles":[[0,1,2]],"uv":[[0,1],[0,0],[1,1]],
             "ids":["port","hem","starboard"],"groups":{"rail":["port","starboard"]}},
        "materialRanges":limits,"materials":parse(PRESETS.as_bytes(),"materials")?,
        "units":{"distance":"m","density":"kg/m²","loads":"N","speed":"m/s","grain":"degrees","compliance":"m/N","tick":"1/60 s"},
        "limits":{"vertices":96,"triangles":160,"edges":256,"bends":224,"seamChains":32,"stitches":64,"attachments":16,"maps":64,
            "renderVertices":512,"renderTriangles":768,"work":3850000,"contactsPerPanel":256,"sceneCasts":128,"documentBytes":MAX_SOURCE,
            "mini":{"vertices":16,"triangles":24,"edges":40,"bends":36,"stitches":8,
              "attachments":4,"renderVertices":64,"renderTriangles":64}},
        "workflow":["Call create with a preset. Keep the source product as a project document.",
            "Inspect or edit using file source or an inline source. Merge patches replace arrays and null removes overrides.",
            "Compile, inspect records and call plugin.run with the optional probe. Merge the typed records under Extensions.cloth after review."],
        "runtime":{"binding":"component records","render":"identity attachment with independently split UV corners","outputs":["source","records","ids","probe"],"config":false}
    }))
}

#[path = "records.rs"]
mod records;

pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    object(args, "args")?;
    match method {
        "describe" => {
            fields(args, "args", &[])?;
            if !files.is_empty() {
                return problem("files", "describe does not accept files");
            }
            return Ok((describe()?, vec![]));
        }
        "create" | "edit" | "validate" | "compile" | "load" => {}
        _ => return problem("method", "unknown Cloth tool"),
    }
    let doc = document(method, args, files)?;
    if encoded(&doc)?.len() > MAX_SOURCE {
        return problem("source", "document exceeds 512 KiB");
    }
    let controls = parse(FIELDS.as_bytes(), "controls")?;
    let p = panels::build(&doc, &controls)?;
    let mut m = mesh::cook(&p.mesh)?;
    if m.xyz
        .iter()
        .any(|&v| v.map(|x| x as f32).iter().map(|x| x * x).sum::<f32>() > 1e8)
    {
        return problem(
            "mesh.positions",
            "a vertex is more than 10000 m from the origin",
        );
    }
    let (textile, material) = bindings::material(&p, &m, &doc)?;
    let anchors = bindings::anchors(&p, &mut m, &doc)?;
    let cost = records::budget(&m, &p, &anchors)?;
    // Rest changes invalidate simulation caches. Dye, pressure, material
    // tuning and solver controls remain independent of attachment identity.
    let rest = sha(
        &json!({"surface":m.surface,"ids":m.index,"panels":p.mesh["panels"],
        "faces":m.names["faces"],"pairs":m.stitches["pairs"],"seams":m.stitches["seam"]}),
    )?;
    let binding = sha(&json!({"rest":rest,"render":m.render,"anchors":anchors}))?;
    m.surface["topology"] = json!(stable(&rest)?);
    m.surface["binding"] = json!(stable(&binding)?);
    merge(&mut m.surface, &p.solver);
    let (records, layout) = records::records(&m, &p, &anchors, &textile, &controls, &doc)?;
    let mut report = json!({
        "valid":true,"schema":1,"preset":doc["preset"],"layout":layout,
        "sourceSha256":sha(&doc)?,"restSha256":rest,"bindingSha256":binding,"assetSha256":sha(&records)?,
        "topology":m.surface["topology"],"binding":m.surface["binding"],
        "counts":{"nodes":m.xyz.len(),"triangles":m.faces.len(),"links":m.links.len(),"hinges":m.hinges.len(),
            "stitches":m.stitches["count"],"mounts":anchors["count"],"renderVertices":m.render["vertices"],
            "renderFaces":m.render["triangles"]},
        "material":material,"massKg":material["massKg"],"areaM2":m.areas.iter().sum::<f64>(),
        "diagnostics":m.diagnostics,"cost":cost
    });
    let probe = records::probe(&p, &anchors, &records, &cost, &mut report);
    let mut products = Vec::new();
    if method == "load" {
        report["load"] = records::load(&p, &m, &textile, &args["wind"])?;
    }
    if matches!(method, "create" | "edit") {
        products.push(product("source", &doc)?);
    }
    if matches!(method, "create" | "edit" | "compile") {
        products.push(product("records", &records)?);
        products.push(product("ids", &m.names)?);
        if let Some(probe) = probe {
            products.push(product("probe", &probe)?);
        }
    }
    Ok((report, products))
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
