//! Small, deterministic JSON document operations. The caller validates the
//! resulting recipe before any product can be returned to the project.
use crate::host::{Files, Product};
use serde_json::{Map, Value};

pub type R<T> = Result<T, String>;
pub type Obj = Map<String, Value>;
pub fn object<'a>(v: &'a Value, p: &str) -> R<&'a Obj> {
    v.as_object().ok_or_else(|| format!("{p} needs an object"))
}
pub fn fields(v: &Value, p: &str, names: &[&str]) -> R<()> {
    for key in object(v, p)?.keys() {
        if !names.contains(&key.as_str()) {
            return Err(format!("{p}/{key} is not a supported field"));
        }
    }
    Ok(())
}
pub fn number(v: &Value, p: &str, a: f64, b: f64) -> R<f64> {
    v.as_f64()
        .filter(|x| x.is_finite() && *x >= a && *x <= b)
        .ok_or_else(|| format!("{p} needs a number in [{a}, {b}]"))
}
pub fn integer(v: &Value, p: &str, a: u32, b: u32) -> R<u32> {
    let n = number(v, p, a as f64, b as f64)?;
    if n.fract() != 0. {
        return Err(format!("{p} needs an integer"));
    }
    Ok(n as u32)
}
pub fn vector<const N: usize>(v: &Value, p: &str, a: f64, b: f64) -> R<[f64; N]> {
    let xs = v
        .as_array()
        .filter(|x| x.len() == N)
        .ok_or_else(|| format!("{p} needs {N} coordinates"))?;
    let mut out = [0.; N];
    for (i, x) in xs.iter().enumerate() {
        out[i] = number(x, &format!("{p}/{i}"), a, b)?;
    }
    Ok(out)
}
pub fn text<'a>(value: &'a Value, path: &str) -> R<&'a str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("{path} needs a nonempty string up to 256 bytes"))
}
pub fn json_product(id: &str, doc: &Value) -> R<Product> {
    let data = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
    if id == "source" && data.len() > 524288 {
        return Err("source exceeds 512 KiB".into());
    }
    Ok(Product::new(id, "application/json", data))
}
pub fn source(args: &Value, files: &Files, catalog: &Value, method: &str) -> R<Value> {
    if files.keys().any(|x| x != "source") {
        return Err("Supply just the source JSON file".into());
    }
    let allowed = if method == "edit" {
        &["preset", "recipe", "changes"][..]
    } else {
        &["preset", "recipe"][..]
    };
    fields(args, "args", allowed)?;
    let has_preset = args.get("preset").is_some();
    let has_recipe = args.get("recipe").is_some();
    if files.len() + usize::from(has_preset) + usize::from(has_recipe) != 1 {
        return Err("Supply one of args.preset, args.recipe or a source JSON file".into());
    }
    let mut doc = if let Some(raw) = files.get("source") {
        if raw.len() > 524288 {
            return Err("source exceeds 512 KiB".into());
        }
        serde_json::from_slice::<Value>(raw).map_err(|e| format!("Invalid source JSON: {e}"))?
    } else if has_preset {
        let name = text(&args["preset"], "args/preset")?;
        catalog["presets"]
            .get(name)
            .ok_or_else(|| format!("Unknown preset {name}"))?
            .clone()
    } else {
        args["recipe"].clone()
    };
    if method == "edit" {
        let steps = args["changes"]
            .as_array()
            .filter(|ops| !ops.is_empty() && ops.len() <= 128)
            .ok_or("args/changes needs 1–128 ordered edits")?;
        for (i, op) in steps.iter().enumerate() {
            change(&mut doc, op).map_err(|e| format!("changes/{i}: {e}"))?;
        }
    }
    shape(&doc, 0)?;
    object(&doc, "source")?;
    if serde_json::to_vec(&doc).map_err(|e| e.to_string())?.len() > 524288 {
        return Err("source exceeds 512 KiB".into());
    }
    Ok(doc)
}

fn shape(v: &Value, depth: usize) -> R<()> {
    if depth > 32 {
        return Err("Recipe exceeds depth 32".into());
    }
    if let Some(m) = v.as_object() {
        for (k, x) in m {
            if k.len() > 128 || matches!(k.as_str(), "__proto__" | "constructor" | "prototype") {
                return Err("Recipe has a reserved or oversized key".into());
            }
            shape(x, depth + 1)?;
        }
    } else if let Some(a) = v.as_array() {
        for x in a {
            shape(x, depth + 1)?;
        }
    }
    Ok(())
}
fn token(s: &str) -> R<String> {
    let mut buf = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '~' {
            buf.push(c);
            continue;
        }
        match it.next() {
            Some('0') => buf.push('~'),
            Some('1') => buf.push('/'),
            _ => return Err("Use ~0 for ~ or ~1 for /".into()),
        }
    }
    Ok(buf)
}
fn index(key: &str) -> R<usize> {
    if key.is_empty()
        || !key.bytes().all(|c| c.is_ascii_digit())
        || key.len() > 1 && key.starts_with('0')
    {
        return Err(format!("Invalid array index {key}"));
    }
    key.parse::<usize>()
        .map_err(|_| "Index outside document".into())
}
fn change(root: &mut Value, op: &Value) -> R<()> {
    fields(op, "operation", &["op", "path", "value"])?;
    let path = text(&op["path"], "path")?;
    let verb = text(&op["op"], "op")?;
    if !matches!(verb, "add" | "replace" | "remove" | "test") {
        return Err("op must be add, replace, remove or test".into());
    }
    if op.get("value").is_some() == (verb == "remove") {
        return Err("Supply value for add, replace and test only".into());
    }
    let parts = path
        .strip_prefix('/')
        .ok_or("Use an absolute JSON Pointer path")?
        .split('/')
        .map(token)
        .collect::<R<Vec<_>>>()?;
    if parts.len() > 32 {
        return Err("Path exceeds 32 levels".into());
    }
    let (last, parents) = parts.split_last().ok_or("Missing property")?;
    let mut at = root;
    let missing = || format!("{path} does not exist");
    for key in parents {
        at = match at {
            Value::Object(m) => m.get_mut(key),
            Value::Array(a) => a.get_mut(index(key)?),
            _ => None,
        }
        .ok_or_else(missing)?;
    }
    let expected = &op["value"];
    match at {
        Value::Object(m) => {
            if verb != "add" && !m.contains_key(last) {
                return Err(missing());
            }
            match verb {
                "test" => {
                    if m.get(last) != Some(expected) {
                        return Err(format!("{path} has changed"));
                    }
                }
                "remove" => {
                    m.remove(last);
                }
                _ => {
                    m.insert(last.clone(), expected.clone());
                }
            }
        }
        Value::Array(a) => {
            let i = if last == "-" && verb == "add" {
                a.len()
            } else {
                index(last)?
            };
            if i > a.len() || i == a.len() && verb != "add" {
                return Err(missing());
            }
            match verb {
                "add" => a.insert(i, expected.clone()),
                "remove" => {
                    a.remove(i);
                }
                "replace" => a[i] = expected.clone(),
                _ => {
                    if &a[i] != expected {
                        return Err(format!("{path} has changed"));
                    }
                }
            }
        }
        _ => return Err(missing()),
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pointer() {
        let mut v = json!({"x/y":[1,2]});
        change(&mut v, &json!({"op":"add","path":"/x~1y/-","value":3})).unwrap();
        change(&mut v, &json!({"op":"remove","path":"/x~1y/1"})).unwrap();
        assert_eq!(v, json!({"x/y":[1,3]}));
        assert!(change(&mut v, &json!({"op":"test","path":"/x~1y/0","value":2})).is_err());
        assert!(change(&mut v, &json!({"op":"remove","path":"/x~1y/02"})).is_err());
    }
}
