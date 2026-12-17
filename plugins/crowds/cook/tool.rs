//! Read-only recipe analysis and transactional edits for the public crowdPlan format.
mod crossings;
mod document;
mod population;
use crate::host::{Files, Product, Reply};
use document::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
type V = [f64; 3];
fn limits() -> Value {
    json!({"members":256,"groups":16,"fields":8,"points":32,"obstacles":32,"perTick":64,"logical":5000,"ambient":10000,"streams":8})
}
fn nonzero(x: V) -> bool {
    x.iter().map(|v| v * v).sum::<f64>() > 1e-12
}
fn delta(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn vec3(v: &Value, p: &str) -> R<V> {
    vector(v, p, -100000., 100000.)
}
fn flag(v: &Value, p: &str) -> R<bool> {
    v.as_bool().ok_or_else(|| format!("{p} needs a boolean"))
}
fn array<'a>(v: &'a Value, k: &str, max: usize) -> R<&'a [Value]> {
    match v.get(k) {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .filter(|a| a.len() <= max)
            .map(|a| a.as_slice())
            .ok_or_else(|| format!("{k} needs an array with at most {max} entries")),
    }
}
fn id<'a>(v: &'a Value, p: &str) -> R<&'a str> {
    let t = text(v, p)?;
    if t.len() > 64
        || matches!(
            t,
            "__proto__"
                | "prototype"
                | "constructor"
                | "valueOf"
                | "toString"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
                | "toLocaleString"
        )
        || t.chars().any(|c| c.is_control())
    {
        Err(format!("{p} needs an unambiguous name of up to 64 bytes"))
    } else {
        Ok(t)
    }
}
// The catalog contains the typed command fields from the guest's own manifest.
// This check runs before constructing flattened buffers or expanding populations.
fn scalar(spec: &Value, x: &Value, path: &str) -> R<()> {
    let lo = spec["min"].as_f64().unwrap_or(-(f32::MAX as f64));
    let hi = spec["max"].as_f64().unwrap_or(f32::MAX as f64);
    match spec["type"].as_str() {
        Some("u32") => {
            integer(x, path, lo.max(0.) as u32, hi.min(u32::MAX as f64) as u32)?;
        }
        Some("f32") => {
            number(x, path, lo, hi)?;
        }
        Some("bool") => {
            flag(x, path)?;
        }
        Some("entity") => {
            if !x.is_null() {
                id(x, path)?;
            }
        }
        Some("vec2") => {
            vector::<2>(x, path, lo, hi)?;
        }
        Some("vec3") => {
            vector::<3>(x, path, lo, hi)?;
        }
        Some("vec4") => {
            vector::<4>(x, path, lo, hi)?;
        }
        _ => return Err(format!("{path} has no known guest type")),
    }
    Ok(())
}
fn typed(schema: &Value, args: &Value, p: &str, required: bool) -> R<()> {
    let specs = object(schema, p)?;
    let fields = object(args, p)?;
    for (k, x) in fields {
        let path = format!("{p}/{k}");
        let spec = specs
            .get(k)
            .ok_or_else(|| format!("{path} is not declared by Crowds"))?;
        if let Some(n) = spec["count"].as_u64() {
            let a = x
                .as_array()
                .filter(|a| a.len() == n as usize)
                .ok_or_else(|| format!("{path} needs exactly {n} entries"))?;
            for (i, v) in a.iter().enumerate() {
                scalar(spec, v, &format!("{path}/{i}"))?;
            }
        } else {
            scalar(spec, x, &path)?;
        }
    }
    if required {
        for (k, s) in specs {
            if s.get("default").is_none() && s["type"] != "entity" && !fields.contains_key(k) {
                return Err(format!("{p}/{k} is required"));
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Schedule {
    calls: BTreeMap<u32, usize>,
    fuel: BTreeMap<u32, u64>,
    commands: Vec<Value>,
    all: Vec<Value>,
    logical: u32,
    ambient: u32,
    streams: BTreeMap<u32, Value>,
}
impl Schedule {
    fn push(
        &mut self,
        c: &Value,
        tick: u32,
        method: &str,
        args: Value,
        path: &str,
        generated: bool,
    ) -> R<()> {
        let schema = c["commands"]
            .get(method)
            .ok_or_else(|| format!("{path}/method needs a public command"))?;
        typed(schema, &args, &format!("{path}/args"), true)?;
        let val = |key: &str| args.get(key).unwrap_or(&schema[key]["default"]);
        let num = |k: &str| val(k).as_f64().unwrap_or(0.);
        match method {
            "stream" => {
                let stream = num("stream") as u32;
                let count = num("count") as u32;
                if self.streams.contains_key(&stream) {
                    return Err(format!("{path}/args/stream repeats stream {stream}"));
                }
                if num("columns") > count as f64 {
                    return Err(format!("{path}/args/columns exceeds the stream population"));
                }
                if !nonzero(vec3(val("direction"), "direction")?) {
                    return Err(format!("{path}/args/direction must be nonzero"));
                }
                let gap = 2. * num("radius") + 0.04;
                if vector::<2>(val("spacing"), "spacing", 0., 80.)?
                    .iter()
                    .any(|x| *x < gap)
                {
                    return Err(format!(
                        "{path}/args/spacing overlaps lane footprints. Minimum {gap} m"
                    ));
                }
                let speed = vector::<2>(val("speed"), "speed", 0., 12.)?;
                if speed[0] > speed[1] {
                    return Err(format!("{path}/args/speed needs increasing limits"));
                }
                self.logical += count;
                if self.logical > 5000 {
                    return Err("Streams exceed 5,000 logical members".into());
                }
                self.streams
                    .insert(stream, json!({"count":count,"stride":num("stride")as u32}));
            }
            "audience" => self.ambient = self.ambient.max(num("count") as u32),
            "configure" => {
                let b = vector::<2>(val("bounds"), "bounds", -100000., 100000.)?;
                if b[0] > b[1] {
                    return Err(format!("{path}/args/bounds needs increasing limits"));
                }
            }
            _ => {}
        }
        let m = self.calls.entry(tick).or_default();
        *m += 1;
        if *m > 64 {
            return Err(format!("Tick {tick} exceeds 64 commands"));
        }
        let f = self.fuel.entry(tick).or_default();
        *f += c["fuel"][method].as_u64().ok_or("Missing method budget")?;
        if *f > 16_000_000 {
            return Err(format!(
                "Tick {tick} exceeds the shared 16,000,000 method fuel reservation"
            ));
        }
        let row = json!({"tick":tick,"method":method,"args":args});
        if generated {
            self.commands.push(row.clone());
        }
        self.all.push(row);
        Ok(())
    }
    fn extra(&mut self, c: &Value, d: &Value, label: &str) -> R<()> {
        for (i, row) in array(d, label, 1024)?.iter().enumerate() {
            let p = format!("{label}/{i}");
            fields(row, &p, &["tick", "method", "args"])?;
            self.push(
                c,
                integer(&row["tick"], &format!("{p}/tick"), 1, u32::MAX)?,
                text(&row["method"], &format!("{p}/method"))?,
                row["args"].clone(),
                &p,
                false,
            )?;
        }
        Ok(())
    }
}

fn describe(c: &Value, args: &Value, files: &Files) -> Reply {
    fields(args, "args", &["command"])?;
    if !files.is_empty() {
        return Err("describe does not accept files".into());
    }
    let mut report = json!({"format":"crowdPlan","units":{"distance":"m","position":"XYZ, +Y up","speed":"m/s","time":"60 Hz ticks"},
   "limits":limits(),"methodFuelPerTick":16_000_000,"member":c["member"],
   "presets":object(&c["presets"],"presets")?.keys().collect::<Vec<_>>(),
   "commands":object(&c["commands"],"commands")?.keys().collect::<Vec<_>>(),
   "usage":"Use create or edit to obtain source. Review with plan. Pass the saved document to crowdPlan in Psychoscript."});
    if let Some(v) = args.get("command") {
        let method = text(v, "command")?;
        let params = c["commands"].get(method).ok_or("Unknown command")?;
        report["selected"] = json!({"method":method,"params":params,"fuel":c["fuel"][method]});
    }
    Ok((report, vec![]))
}
pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    let c: Value = serde_json::from_str(include_str!("catalog.json")).map_err(|e| e.to_string())?;
    if method == "describe" {
        return describe(&c, args, files);
    }
    if !matches!(method, "create" | "edit" | "plan" | "validate") {
        return Err("Unknown Crowds tool".into());
    }
    let d = source(args, files, &c, method)?;
    match population::plan(&c, &d) {
        Err(e) if method == "validate" => Ok((json!({"valid":false,"errors":[e]}), vec![])),
        Err(e) => Err(e),
        Ok(plan) => {
            let result: Vec<Product> = match method {
                "create" | "edit" => vec![json_product("source", &d)?],
                "plan" => vec![json_product("plan", &plan)?],
                _ => vec![],
            };
            let summary = json!({"valid":true,"errors":[],"groups":plan["preview"]["groups"],"budget":plan["preview"]["budget"],
       "peakMethodFuel":plan["peakMethodFuel"],"spawnBounds":plan["spawnBounds"],"nearestSurfaceGapM":plan["nearestSurfaceGapM"],
       "scope":"Authored spawn footprints and initial schedule. Live collision tests and subsequent dynamic commands remain project checks."});
            Ok((summary, result))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_catalog_compiles() {
        let empty = Files::new();
        let (info, products) = handle("describe", &json!({}), &empty).unwrap();
        assert!(products.is_empty());
        for preset in info["presets"].as_array().unwrap() {
            let (report, docs) = handle("create", &json!({"preset":preset}), &empty).unwrap();
            assert_eq!(docs[0].id, "source");
            let input = Files::from([("source".to_owned(), docs[0].data.as_slice())]);
            let (check, analysis) = handle("plan", &json!({}), &input).unwrap();
            assert_eq!(check["valid"], true);
            assert_eq!(report, check);
            assert_eq!(analysis[0].id, "plan");
        }
    }
    #[test]
    fn invalid_edits_never_commit() {
        let update = json!({"preset":"walkers","changes":[{"op":"replace","path":"/groups/0/count","value":257}]});
        assert!(handle("edit", &update, &Files::new()).is_err());
        let invalid = json!({"recipe":{"groups":[{"name":"x","count":4,"from":[0,0,0],"formation":{"spacing":[0.16,1],"columns":4}}]}});
        let (report, products) = handle("validate", &invalid, &Files::new()).unwrap();
        assert_eq!(report["valid"], false);
        assert!(products.is_empty());
    }
}
