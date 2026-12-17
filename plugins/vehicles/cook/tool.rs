//! Pure authoring guest for the public Vehicles assembly format.
mod assembly;
mod document;
mod dynamics;
#[path = "../src/principal.rs"]
mod principal;
mod resolve;
mod rigid;
use crate::host::{Files, Product, Reply};
use document::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
type V = [f64; 3];
type Q = [f64; 4];
type Poses = BTreeMap<String, Pose>;
const ZERO: V = [0.; 3];
const IDENTITY: Q = [0., 0., 0., 1.];
const XYZ: [V; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
#[derive(Copy, Clone)]
struct Pose {
    at: V,
    q: Q,
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn dot(a: V, b: V) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn mul([x, y, z, w]: Q, [u, v, r, s]: Q) -> Q {
    [
        w * u + x * s + y * r - z * v,
        w * v - x * r + y * s + z * u,
        w * r + x * v - y * u + z * s,
        w * s - x * u - y * v - z * r,
    ]
}
fn rotate(q: Q, [a, b, c]: V) -> V {
    let [x, y, z, w] = q;
    let [i, j, k, _] = mul(mul(q, [a, b, c, 0.]), [-x, -y, -z, w]);
    [i, j, k]
}
fn hash(name: &str) -> u32 {
    name.encode_utf16()
        .fold(2166136261, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}
fn ident(s: &str, n: usize, p: &str) -> R<()> {
    if s.is_empty()
        || s.len() > n
        || !s.as_bytes()[0].is_ascii_alphabetic()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || matches!(
            s,
            "prototype"
                | "constructor"
                | "toString"
                | "valueOf"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "toLocaleString"
                | "propertyIsEnumerable"
        )
    {
        return Err(format!(
            "{p} needs a name starting with a letter, with at most {n} letters, digits, dashes or underscores"
        ));
    }
    Ok(())
}
fn name<'a>(v: &'a Value, path: &str) -> R<&'a str> {
    let s = text(v, path)?;
    ident(s, 63, path)?;
    Ok(s)
}
fn unit<const N: usize>(v: &Value, p: &str) -> R<[f64; N]> {
    let a = vector::<N>(v, p, -1.001, 1.001)?;
    if (a.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.).abs() >= 0.0001 {
        return Err(format!("{p} must have unit length"));
    }
    Ok(a)
}
fn n(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.)
}
fn shown(v: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for &k in keys {
        out[k] = v[k].clone();
    }
    out
}
fn within(v: &Value, p: &str, k: &str, lower: f64, upper: f64) -> R<f64> {
    number(&v[k], &format!("{p}/{k}"), lower, upper)
}
fn kind(v: &Value) -> &str {
    v["type"].as_str().unwrap_or("")
}
fn selected(s: &str) -> bool {
    matches!(
        s,
        "thruster" | "propeller" | "aerofoil" | "rudder" | "hover"
    )
}
fn powers(s: &str) -> bool {
    matches!(
        s,
        "engine" | "motor" | "gearbox" | "clutch" | "differential"
    )
}
fn catalog() -> R<Value> {
    serde_json::from_str(include_str!("catalog.json")).map_err(|e| e.to_string())
}
fn describe(c: &Value, args: &Value, files: &Files) -> Reply {
    fields(args, "args", &["type"])?;
    if !files.is_empty() {
        return Err("describe does not accept files".into());
    }
    let schema = &c["schema"];
    let mut report = shown(
        schema,
        &[
            "schema",
            "version",
            "capacity",
            "mutable",
            "capabilities",
            "units",
        ],
    );
    report["presets"] = json!(object(&c["presets"], "presets")?.keys().collect::<Vec<_>>());
    report["types"] = json!(
        object(&schema["types"], "types")?
            .keys()
            .collect::<Vec<_>>()
    );
    report["assembly"] = schema["base"].clone();
    report["workflow"] = json!(
        "Create or edit a source, review its plan, then pass the saved recipe to vehicleTools.bind in Psychoscript."
    );
    if let Some(key) = args.get("type") {
        let t = text(key, "type")?;
        let defaults = schema["types"].get(t).ok_or("Unknown part type")?;
        let mut part = object(&schema["mount"], "mount")?.clone();
        part.extend(object(defaults, t)?.clone());
        part.insert("type".into(), key.clone());
        report["part"] = Value::Object(part);
    }
    Ok((report, Vec::new()))
}

const COUNTS: [&str; 5] = ["vehicles", "casts", "fuel", "bytesPerStage", "records"];
fn budget(cap: &Value, totals: [u64; 5]) -> Value {
    let mut errors = Vec::new();
    let mut demand = json!({});
    let mut left = json!({});
    for (key, q) in COUNTS.into_iter().zip(totals) {
        let hi = cap[key].as_u64().unwrap_or_default();
        demand[key] = json!(q);
        left[key] = json!(hi as i64 - q as i64);
        if q > hi {
            errors.push(json!({"path":format!("capacity.{key}"),"requested":q,"available":hi,"expected":format!("up to {hi}"),
       "fix":format!("Reduce active demand by {} or split the level",q-hi)}));
        }
    }
    json!({"ok":errors.is_empty(),"demand":demand,"capacity":cap,"errors":errors,"remaining":left})
}
fn fleet(c: &Value, args: &Value, files: &Files) -> Reply {
    fields(args, "args", &["entries"])?;
    let entries = args["entries"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 64)
        .ok_or("entries needs 1–64 proposed assemblies")?;
    let mut used = BTreeSet::new();
    let mut totals = [0u64; 5];
    let mut rows = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let path = format!("entries/{i}");
        fields(entry, &path, &["count", "preset", "file", "recipe"])?;
        let quantity = if let Some(x) = entry.get("count") {
            integer(x, &path, 1, 65535)? as u64
        } else {
            1
        };
        let mut input = object(entry, &path)?.clone();
        input.remove("count");
        let mut docs = Files::new();
        if let Some(ref id) = input.remove("file") {
            let id = text(id, &path)?;
            let bytes = files
                .get(id)
                .ok_or_else(|| format!("{path} references missing file {id}"))?;
            if !used.insert(id.to_string()) {
                return Err(format!(
                    "{path} duplicates a file. Use count to repeat an assembly"
                ));
            }
            docs.insert("source".into(), *bytes);
        }
        let value =
            source(&Value::Object(input), &docs, c, "plan").map_err(|e| format!("{path} {e}"))?;
        let recipe = assembly::plan(c, &value).map_err(|e| format!("{path} {e}"))?;
        let per = &recipe["preview"]["plan"]["demand"];
        for (i, k) in COUNTS.iter().enumerate() {
            totals[i] += per[k].as_u64().ok_or("Bad budget field")? * quantity;
        }
        rows.push(json!({"entry":i,"count":quantity,"each":per,"name":recipe["recipe"]["name"]}));
    }
    if used.len() != files.len() {
        return Err("Reference each file in entries".into());
    }
    let mut report = budget(&c["schema"]["capacity"], totals);
    report["valid"] = report["ok"].clone();
    report["entries"] = json!(rows);
    report["scope"] =
        json!("Vehicle component estimates at full update rate. Budget other plugins separately.");
    Ok((report, vec![]))
}
pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    let c = catalog()?;
    match method {
        "describe" => return describe(&c, args, files),
        "fleet" => return fleet(&c, args, files),
        "create" | "edit" | "validate" | "plan" => {}
        _ => return Err("Unknown Vehicles tool".into()),
    }
    let d = source(args, files, &c, method)?;
    match assembly::plan(&c, &d) {
        Err(e) if method == "validate" => Ok((json!({"valid":false,"errors":[e]}), vec![])),
        Err(e) => Err(e),
        Ok(q) => {
            let products: Vec<Product> = match method {
                "create" | "edit" => vec![json_product("source", &d)?],
                "plan" => vec![json_product("plan", &q)?],
                _ => vec![],
            };
            let report = json!({"valid":true,"errors":[],"body":q["actor"]["target"],"preview":q["preview"],"remaining":q["remaining"],"wheelOrder":q["wheelOrder"],"moduleOrder":q["moduleOrder"]});
            Ok((report, products))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_presets() {
        let c = catalog().unwrap();
        for (key, recipe) in c["presets"].as_object().unwrap() {
            let plan = assembly::plan(&c, recipe).unwrap_or_else(|msg| panic!("{key} {msg}"));
            assert_eq!(plan["preview"]["plan"]["ok"], true);
        }
    }
}

#[cfg(test)]
mod interface_tests {
    use super::*;
    #[test]
    fn differential_overrides_and_ordered_edits() {
        let args = json!({"recipe":{"preset":"coupe","parts":{"motor":{"powerKW":146}}}});
        let empty = Files::new();
        let (_, files) = handle("create", &args, &empty).unwrap();
        assert_eq!(files[0].id, "source");
        let source = Files::from([("source".into(), files[0].data.as_slice())]);
        let (_, result) = handle("plan", &json!({}), &source).unwrap();
        let q: Value = serde_json::from_slice(&result[0].data).unwrap();
        assert_eq!(q["provenance"]["parts.motor.powerKW"], "project");
        assert_eq!(q["provenance"]["parts.motor.outputs"], "preset");
        assert_eq!(q["provenance"]["parts.motor.efficiency"], "default");
        let bad = json!({"changes":[{"op":"test","path":"/parts/motor/powerKW","value":146},
      {"op":"replace","path":"/parts/motor/powerKW","value":-1}]});
        assert!(handle("edit", &bad, &source).is_err());
        let (report, none) = handle("validate", &json!({}), &source).unwrap();
        assert_eq!(report["valid"], true);
        assert!(none.is_empty());
    }
    #[test]
    fn fleet_limits() {
        let input = json!({"entries":[{"preset":"coupe","count":17}]});
        let (report, outputs) = handle("fleet", &input, &Files::new()).unwrap();
        assert!(outputs.is_empty());
        assert_eq!(report["remaining"]["vehicles"], -1);
        assert_eq!(report["errors"][0]["path"], "capacity.vehicles");
    }
}
