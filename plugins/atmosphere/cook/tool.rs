//! Pure Atmosphere authoring tools. Authored weather and live weather stay distinct.
use crate::host::{Files, Product, Reply};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

mod direction;
mod validate;
const LAST: u64 = 16_777_215;
const DOC: usize = 512 * 1024;
type Check<T> = Result<T, String>;
fn fail(path: &str, detail: &str) -> String {
    format!("atmosphere.{path} — {detail}")
}
fn check(pass: bool, path: &str, detail: &str) -> Check<()> {
    if pass {
        Ok(())
    } else {
        Err(fail(path, detail))
    }
}
fn obj<'a>(v: &'a Value, p: &str) -> Check<&'a serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| fail(p, "expected an object"))
}
fn list<'a>(v: &'a Value, p: &str, min: usize, max: usize) -> Check<&'a [Value]> {
    v.as_array()
        .filter(|a| (min..=max).contains(&a.len()))
        .map(|a| a.as_slice())
        .ok_or_else(|| fail(p, &format!("expected {min}..{max} entries")))
}
fn fields(v: &Value, p: &str, names: &str) -> Check<()> {
    for k in obj(v, p)?.keys() {
        check(
            names.split_whitespace().any(|s| s == k),
            &format!("{p}.{k}"),
            "unrecognized property",
        )?
    }
    Ok(())
}
fn number(v: &Value, p: &str, lo: f64, hi: f64) -> Check<f64> {
    v.as_f64()
        .filter(|x| (lo..=hi).contains(x))
        .ok_or_else(|| fail(p, &format!("expected {lo}..{hi}")))
}
fn integer(v: &Value, p: &str, min: u64, max: u64) -> Check<u64> {
    v.as_u64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| fail(p, &format!("expected integer {min}..{max}")))
}
fn xyz(v: &Value, p: &str, lo: f64, hi: f64) -> Check<[f64; 3]> {
    let a = list(v, p, 3, 3)?;
    Ok([
        number(&a[0], p, lo, hi)?,
        number(&a[1], p, lo, hi)?,
        number(&a[2], p, lo, hi)?,
    ])
}
fn short(v: &Value, p: &str) -> Check<()> {
    let s = v.as_str().ok_or_else(|| fail(p, "expected a string"))?;
    check(
        s.len() <= 40
            && s.as_bytes()
                .first()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        p,
        "use 1..40 letters, digits, hyphens or underscores, with a letter first",
    )
}
fn preset(name: &str) -> Check<Value> {
    let raw = match name {
        "harbour" => include_str!("../presets/harbour.json"),
        "mountain" => include_str!("../presets/mountain.json"),
        _ => return Err(fail("preset", "expected harbour or mountain")),
    };
    serde_json::from_str(raw).map_err(|e| e.to_string())
}
fn source(files: &Files) -> Check<Value> {
    let bytes = files
        .get("source")
        .filter(|_| files.len() == 1)
        .ok_or_else(|| fail("source", "supply only the source JSON file"))?;
    check(bytes.len() <= DOC, "source", "exceeds 512 KiB")?;
    let v = serde_json::from_slice(bytes).map_err(|e| fail("source", &e.to_string()))?;
    obj(&v, "source")?;
    Ok(v)
}
fn merge(target: &mut Value, patch: &Value, depth: usize) -> Check<()> {
    check(depth <= 8, "patch", "excessive nesting")?;
    if let (Some(dst), Some(src)) = (target.as_object_mut(), patch.as_object()) {
        for (k, v) in src {
            check(
                !matches!(k.as_str(), "__proto__" | "constructor" | "prototype"),
                "patch",
                "invalid property name",
            )?;
            merge(dst.entry(k).or_insert(Value::Null), v, depth + 1)?;
        }
    } else {
        *target = patch.clone()
    }
    Ok(())
}
fn modify(data: &mut Value, args: &Value, editing: bool) -> Check<()> {
    if let Some(patch) = args.get("patch") {
        check(!obj(patch, "patch")?.is_empty(), "patch", "empty patch")?;
        for k in ["schema", "version", "discrete"] {
            check(
                patch.get(k).is_none(),
                k,
                "managed by the weather source format",
            )?;
        }
        merge(data, patch, 0)?;
    }
    for (key, section) in [("appendTrack", "tracks"), ("appendStrike", "strikes")] {
        if let Some(item) = args.get(key) {
            obj(item, key)?;
            let rows = data[section]
                .as_array_mut()
                .ok_or_else(|| fail(section, "expected array"))?;
            rows.push(item.clone());
            if section == "tracks" {
                rows.sort_by_key(|v| v["start"].as_u64().unwrap_or(0))
            }
        }
    }
    if editing {
        check(
            !obj(args, "args")?.is_empty(),
            "args",
            "supply patch, appendTrack or appendStrike",
        )?;
        data["version"] = json!(integer(&data["version"], "version", 1, LAST - 1)? + 1);
    }
    Ok(())
}
fn product(id: &str, data: &Value) -> Check<Product> {
    let bytes = serde_json::to_vec(data).map_err(|e| e.to_string())?;
    check(
        bytes.len() <= if id == "source" { DOC } else { 2 * 1024 * 1024 },
        id,
        "product exceeds the byte budget",
    )?;
    Ok(Product::new(id, "application/json", bytes))
}
pub fn handle(method: &str, args: &Value, files: &Files) -> Reply {
    let allowed = match method {
        "describe" => "section",
        "create" => "preset patch",
        "edit" => "patch appendTrack appendStrike",
        "validate" => "",
        "frames" => "ticks",
        "compile" => "start count listener layers",
        "timeline" => "listener",
        _ => return Err(fail("method", "unrecognized tool")),
    };
    fields(args, "args", allowed)?;
    if matches!(method, "describe" | "create") {
        check(files.is_empty(), "files", "this tool takes no files")?
    }
    let wire: Value = serde_json::from_str(include_str!("wire.json")).map_err(|e| e.to_string())?;
    if method == "describe" {
        let tools: Value =
            serde_json::from_str(include_str!("tools.json")).map_err(|e| e.to_string())?;
        let mut r = json!({"schema":1,"presets":["harbour","mountain"],"tools":tools,
      "pointLight":{"grant":"lights.write","defaultLumens":0,"peakLumens":200000,"radiusMetres":[0.1,100],
        "coordinateLimitMetres":10000,"priority":20,"capacity":8,"sharedSlots":16,"tileSlots":8},
      "sections":["configure","region","precip","flow","cloud","upper","open","shed","covered","rates","audio","strikes"],
      "trackSections":["region","precip","flow","cloud","upper","rates","audio"],
      "track":{"section":"region","start":21,"ticks":40,"ease":"smoothstep","fields":{"wind":[3,0,2],"rain":0.25}},
      "limits":{"sourceBytes":DOC,"tracks":64,"strikes":8,"keys":256,"lastTick":LAST,"cells":256,"commandTicks":64,"sampleTicks":16},
      "units":{"space":"XYZ metres, Y up","wind":"m/s","precip":"rain, snow, hail","rateHz":60,"audioHz":48000,"sampleFramesPerTick":800},
      "clock":"Later tracks interrupt only their named fields. Use linear, smoothstep, or a zero-tick cut. Discrete fields and rotations need switchTick inside the track.",
      "runtimeBinding":false,"source":"Pass the JSON object to weatherCheck and weatherDirect in presets/library.psy."});
        if let Some(section) = args.get("section") {
            r["fields"] = validate::description(section.as_str().unwrap_or(""), &wire)?;
        }
        return Ok((r, vec![]));
    }
    let mut data = if method == "create" {
        preset(args["preset"].as_str().unwrap_or(""))?
    } else {
        source(files)?
    };
    if matches!(method, "edit" | "create") {
        modify(&mut data, args, method == "edit")?
    }
    let grid = validate::source_deck(&data, &wire)?;
    let doc = product("source", &data)?;
    let mut report = json!({"name":data["name"],"version":data["version"],"gridCells":grid,"requestedFieldBytes":48+32*grid,
    "tracks":data["tracks"].as_array().unwrap().len(),"strikes":data["strikes"].as_array().unwrap().len(),
    "sourceBytes":doc.data.len(),"canonicalSha256":format!("{:x}",Sha256::digest(&doc.data)),
    "scope":"Directed values. Project assets, feedback, weather samples, audio cues, guest receipts and rendering are checked when playing."});
    let mut out = Vec::new();
    if method == "edit" || method == "create" {
        out.push(doc)
    }
    if matches!(method, "frames" | "compile" | "timeline") {
        let (name, result) = direction::run(method, args, &data, &mut report)?;
        out.push(product(name, &result)?)
    }
    Ok((report, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(method: &str, args: Value, src: Option<&Value>) -> Check<Value> {
        let data = serde_json::to_vec(&src).unwrap();
        let mut f = Files::new();
        if src.is_some() {
            f.insert("source".to_string(), &data);
        }
        handle(method, &args, &f).map(|(report, b)| {
            b.first()
                .map(|p| serde_json::from_slice(&p.data).unwrap())
                .unwrap_or(report)
        })
    }
    #[test]
    fn both_presets() {
        for name in ["harbour", "mountain"] {
            let d = run("create", json!({"preset":name}), None).unwrap();
            assert_eq!(d, preset(name).unwrap());
            let a = run("validate", json!({}), Some(&d)).unwrap();
            assert_eq!(a["gridCells"], 245);
            let b = run("compile", json!({"count":2}), Some(&d)).unwrap();
            assert_eq!(b["rows"][0]["commands"].as_array().unwrap().len(), 7);
            if name == "harbour" {
                assert_eq!(
                    b["rows"][1]["commands"],
                    json!([{"name":"setRegion","args":{"id":1,"mask":8192,"center":[-239.6,40.0,0.0]}}])
                );
            }
        }
    }
    #[test]
    fn interruption_and_switch() {
        let d=run("create",json!({"preset":"harbour","patch":{"region":{"rain":0},"tracks":[
      {"section":"region","start":0,"ticks":120,"ease":"linear","fields":{"rain":1}},
      {"section":"cloud","start":20,"ticks":40,"ease":"smoothstep","switchTick":43,"fields":{"shape":4,"density":0.29}},
      {"section":"region","start":60,"ticks":60,"ease":"linear","fields":{"rain":0}}]}}),None).unwrap();
        let s = run("frames", json!({"ticks":[90,43,42,60,120]}), Some(&d)).unwrap();
        let q = &s["rows"];
        assert_eq!(q[0]["frame"]["region"]["rain"], 0.25);
        assert_eq!(q[1]["frame"]["cloud"]["shape"], 4);
        assert_eq!(q[2]["frame"]["cloud"]["shape"], 2);
        assert_eq!(q[3]["frame"]["region"]["rain"], 0.5);
        assert_eq!(q[4]["frame"]["region"]["rain"], 0);
    }
    #[test]
    fn timing() {
        let mut d = preset("harbour").unwrap();
        d["audio"]["timing"] = json!("sample");
        d["strikes"][0]["point"] = json!([0, 0, 0]);
        let values = run("timeline", json!({"listener":[0,0,4]}), Some(&d)).unwrap();
        let e = &values["events"][0];
        assert_eq!(e["offsetSamples"], 560);
        assert_eq!(e["dueTick"], 601);
        assert_eq!(e["guestThunderTick"], 602);
        assert_eq!(e["lateIfConfirmedNextTick"], true);
    }
    #[test]
    fn field_and_curve_constraints() {
        let d = preset("mountain").unwrap();
        for patch in [
            json!({"configure":{"windAxis":[0,0,0],"lanes":255}}),
            json!({"configure":{"resolution":[8,8,8]}}),
            json!({"configure":{"span":[9,0.1,20],"fade":2}}),
            json!({"open":{"id":3}}),
            json!({"region":{"fade":700}}),
            json!({"upper":{"id":1}}),
            json!({"region":{"snwo":0.3}}),
            json!({"tracks":[{"section":"cloud","start":22,"ticks":2,"ease":"linear","fields":{"shape":3}}]}),
            json!({"tracks":[{"section":"region","start":22,"ticks":2,"ease":"linear","fields":{"fade":700}}]}),
        ] {
            assert!(run("edit", json!({"patch":patch}), Some(&d)).is_err());
        }
    }
}
