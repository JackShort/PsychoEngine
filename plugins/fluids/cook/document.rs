//! Bounded JSON documents, atomic edits and the public runtime field contract.
use crate::host::{Files, Product};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub type Result<T> = std::result::Result<T, String>;
const LIMIT: usize = 512 * 1024;

pub fn object<'a>(v: &'a Value, path: &str) -> Result<&'a serde_json::Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| format!("{path} expects an object"))
}
pub fn check_keys(v: &Value, path: &str, keys: &[&str]) -> Result<()> {
    for key in object(v, path)?.keys() {
        if !keys.contains(&key.as_str()) {
            return Err(format!("{path}.{key} is unknown"));
        }
    }
    Ok(())
}
pub fn id<'a>(v: &'a Value, path: &str) -> Result<&'a str> {
    let name = v.as_str().ok_or_else(|| format!("{path} expects a name"))?;
    if name.len() > 48
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err(format!(
            "{path} needs 1 to 48 ASCII letters, digits and underscores beginning with a letter"
        ));
    }
    Ok(name)
}
pub fn list<'a>(v: &'a Value, k: &str, path: &str, max: usize) -> Result<&'a [Value]> {
    match v.get(k) {
        None => Ok(&[]),
        Some(Value::Array(rows)) if rows.len() <= max => Ok(rows),
        _ => Err(format!(
            "{path}.{k} expects an array of at most {max} entries"
        )),
    }
}
pub fn number(v: &Value, path: &str, min: f64, max: f64) -> Result<f64> {
    v.as_f64()
        .filter(|x| x.is_finite() && *x >= min && *x <= max)
        .ok_or_else(|| format!("{path} expects a finite number within [{min}, {max}]"))
}
pub fn uint(v: &Value, path: &str, min: u64, max: u64) -> Result<u64> {
    v.as_u64()
        .filter(|x| *x >= min && *x <= max)
        .ok_or_else(|| format!("{path} expects an integer within [{min}, {max}]"))
}
pub fn vector(v: &Value, path: &str, n: usize, min: f64, max: f64) -> Result<Vec<f64>> {
    let xs = v
        .as_array()
        .filter(|a| a.len() == n)
        .ok_or_else(|| format!("{path} needs {n} numbers"))?;
    xs.iter()
        .enumerate()
        .map(|(i, x)| number(x, &format!("{path}[{i}]"), min, max))
        .collect()
}
pub fn len(xs: &[f64]) -> f64 {
    xs.iter().map(|x| x * x).sum::<f64>().sqrt()
}
pub fn schema() -> Value {
    serde_json::from_str(include_str!("fields.json")).expect("compiled input contract")
}
fn field(v: &Value, desc: &Value, path: &str) -> Result<()> {
    let lo = desc["min"].as_f64().unwrap_or(-f32::MAX as f64);
    let hi = desc["max"].as_f64().unwrap_or(f32::MAX as f64);
    match desc["type"].as_str().unwrap_or("") {
        "bool" if v.is_boolean() => (),
        "entity" => {
            id(v, path)?;
        }
        "u32" => {
            uint(v, path, lo.max(0.) as u64, hi.min(u32::MAX as f64) as u64)?;
        }
        "f32" => {
            number(v, path, lo, hi)?;
        }
        q @ ("vec2" | "vec3" | "vec4" | "quat") => {
            let n = match q {
                "vec2" => 2,
                "vec3" => 3,
                _ => 4,
            };
            let xs = vector(v, path, n, lo, hi)?;
            if q == "quat" && (len(&xs) - 1.).abs() > 0.00004 {
                return Err(format!("{path} needs a unit quaternion"));
            }
        }
        _ => return Err(format!("{path} expects {}", desc["type"])),
    }
    Ok(())
}
pub fn typed(v: &Value, desc: &Value, path: &str, all: bool) -> Result<()> {
    let rules = object(desc, "field contract")?;
    for (k, v) in object(v, path)? {
        let p = format!("{path}.{k}");
        let d = rules.get(k).ok_or_else(|| format!("{p} is unknown"))?;
        if let Some(n) = d["count"].as_u64() {
            let xs = v
                .as_array()
                .filter(|xs| xs.len() == n as usize)
                .ok_or_else(|| format!("{p} needs exactly {n} entries"))?;
            for (i, x) in xs.iter().enumerate() {
                field(x, d, &format!("{p}[{i}]"))?;
            }
        } else {
            field(v, d, &p)?;
        }
    }
    if all {
        for k in rules.keys() {
            if v.get(k).is_none() {
                return Err(format!("{path}.{k} is required"));
            }
        }
    }
    Ok(())
}
/// Preserve a document identity across browser and engine JSON round trips.
/// JavaScript writes integral floats and negative zero as integer tokens.
pub fn normalize(value: &mut Value) {
    match value {
        Value::Array(a) => a.iter_mut().for_each(normalize),
        Value::Object(o) => o.values_mut().for_each(normalize),
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64() {
                if x.abs() <= 9_007_199_254_740_991. && x.fract() == 0. {
                    *n = (x as i64).into();
                }
            }
        }
        _ => (),
    }
}
pub fn product(name: &str, v: &Value) -> Result<Product> {
    let data = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    if data.len() > LIMIT {
        return Err(format!("{name} exceeds 512 KiB"));
    }
    Ok(Product::new(name, "application/json", data))
}
pub fn digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap()))
}
pub fn read(args: &Value, files: &Files) -> Result<Value> {
    if files.len() > 1 || files.keys().any(|k| k != "source") {
        return Err("Supply one JSON file with id source".into());
    }
    let v = match (files.get("source"), args.get("source")) {
        (Some(bytes), None) if bytes.len() <= LIMIT => {
            serde_json::from_slice(bytes).map_err(|e| format!("source JSON {e}"))?
        }
        (None, Some(v)) => v.clone(),
        _ => {
            return Err(
                "Supply exactly one source document at most 512 KiB as a file or inline".into(),
            );
        }
    };
    object(&v, "source")?;
    if serde_json::to_vec(&v).unwrap().len() > LIMIT {
        return Err("source exceeds 512 KiB".into());
    }
    Ok(v)
}
pub fn patch(mut source: Value, args: &Value) -> Result<Value> {
    normalize(&mut source);
    let mut canonical = args.clone();
    normalize(&mut canonical);
    let ops = list(&canonical, "ops", "args", 32)?;
    if ops.is_empty() {
        return Err("edit expects 1 to 32 ops".into());
    }
    if let Some(expected) = args.get("expected") {
        if expected.as_str() != Some(&digest(&source)) {
            return Err("expected differs from the source document fingerprint".into());
        }
    }
    for (i, op) in ops.iter().enumerate() {
        let tag = format!("ops[{i}]");
        check_keys(op, &tag, &["op", "path", "value"])?;
        let action = op["op"]
            .as_str()
            .ok_or_else(|| format!("{tag}.op is required"))?;
        let path = op["path"]
            .as_str()
            .filter(|s| s.starts_with('/') && s.len() <= 256 && s.matches('/').count() <= 12)
            .ok_or_else(|| format!("{tag}.path needs an absolute JSON Pointer up to 12 levels"))?;
        let error = || format!("{tag} cannot {action} {path}");
        if !matches!(action, "add" | "replace" | "remove" | "test")
            || op.get("value").is_some() == (action == "remove")
        {
            return Err(error());
        }
        for token in path.split('~').skip(1) {
            if !token.starts_with(['0', '1']) {
                return Err(error());
            }
        }
        let (parent, key) = path.rsplit_once('/').unwrap();
        let key = key.replace("~1", "/").replace("~0", "~");
        let x = source.pointer_mut(parent).ok_or_else(error)?;
        if action == "test" {
            let actual = if x.is_object() {
                x.get(&key)
            } else {
                key.parse::<usize>()
                    .ok()
                    .filter(|j| j.to_string() == key)
                    .and_then(|j| x.get(j))
            };
            if actual != Some(&op["value"]) {
                return Err(error());
            }
            continue;
        }
        match x {
            Value::Object(o) => {
                if action != "add" && !o.contains_key(&key) {
                    return Err(error());
                }
                if action == "remove" {
                    o.remove(&key);
                } else {
                    o.insert(key, op["value"].clone());
                }
            }
            Value::Array(a) => {
                let j = if key == "-" && action == "add" {
                    a.len()
                } else {
                    let j = key.parse::<usize>().map_err(|_| error())?;
                    if j.to_string() != key {
                        return Err(error());
                    }
                    j
                };
                match action {
                    "add" if j <= a.len() => a.insert(j, op["value"].clone()),
                    "replace" if j < a.len() => a[j] = op["value"].clone(),
                    "remove" if j < a.len() => {
                        a.remove(j);
                    }
                    _ => return Err(error()),
                }
            }
            _ => return Err(error()),
        }
    }
    Ok(source)
}
pub fn notes() -> Value {
    json!({"version":1,"source":"Select a source JSON file or pass args.source. Up to 512 KiB.",
 "edit":"Atomic JSON Pointer operations add, replace, remove and test. Supply ops[1..32]. Optional expected uses report.documentSha256 over canonical source. Pass the engine document revision separately to plugin.apply.",
 "write":"Review files.source and dry-run plugin.apply. A plan lists public calls for the project. No runtime configuration is installed by this tool."})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_tokens() {
        let mut v = json!({"x":[0.0,-0.0,1.0,2.5,[-3.0]]});
        normalize(&mut v);
        assert_eq!(v, json!({"x":[0,0,1,2.5,[-3]]}));
        assert!(patch(v, &json!({"ops":[{"op":"test","path":"/x/00","value":0}]})).is_err());
    }
    #[test]
    fn roundtrip() {
        let v = json!({"a":[2],"b/c":"ok"});
        let p = patch(
            v.clone(),
            &json!({"expected":digest(&v),"ops":[
 {"op":"test","path":"/b~1c","value":"ok"},{"op":"replace","path":"/a/0","value":4},
 {"op":"add","path":"/a/-","value":5},{"op":"remove","path":"/a/0"}]}),
        )
        .unwrap();
        assert_eq!(p["a"], json!([5]));
        for op in [
            json!({"op":"test","path":"/missing","value":null}),
            json!({"op":"add","path":"/a/4","value":1}),
            json!({"op":"replace","path":"/not_here","value":0}),
        ] {
            assert!(patch(v.clone(), &json!({"ops":[op]})).is_err());
        }
    }
}
