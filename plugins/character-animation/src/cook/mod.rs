//! Pure, bounded native character-animation cooker (ported 1:1 from legacy `cook/`).
//!
//! Compiles editable JSON recipes for `rig`, `speech`, `motion`, and `attention` documents
//! into native `character-animation.*` entity components, profiles, and smoke probe cases.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub mod attention;
pub mod motion;
pub mod rig;
pub mod speech;

/// Named binary input attachments (`source`, `samples`, `samples2`..`samples7`).
pub type Files<'a> = BTreeMap<String, &'a [u8]>;

/// Cooked JSON output artifact produced by a cooker command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub mime: &'static str,
    pub data: Vec<u8>,
}

impl Product {
    pub fn new(id: &str, mime: &'static str, data: Vec<u8>) -> Self {
        Self {
            id: id.to_owned(),
            mime,
            data,
        }
    }
}

pub type Reply = Result<(Value, Vec<Product>), String>;

type R<T> = Result<T, String>;
type Obj = Map<String, Value>;

pub const MAX_DOC: usize = 16 * 1024 * 1024;
pub const MAX_SAMPLES: usize = 64 * 1024 * 1024;
const JSON: &str = "application/json";
const ZERO: [f64; 4] = [0.0; 4];
const IDENTITY: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

fn need(ok: bool, path: &str, why: &str) -> R<()> {
    if ok {
        Ok(())
    } else {
        Err(format!("{path}: {why}"))
    }
}

fn obj<'a>(v: &'a Value, path: &str) -> R<&'a Obj> {
    v.as_object()
        .ok_or_else(|| format!("{path}: expected an object"))
}

fn keys<'a>(v: &'a Value, path: &str, allowed: &str) -> R<&'a Obj> {
    let map = obj(v, path)?;
    for k in map.keys() {
        if !allowed.split_ascii_whitespace().any(|x| x == k) {
            return Err(format!(
                "{path}.{}: unsupported field",
                k.chars().take(100).collect::<String>()
            ));
        }
    }
    Ok(map)
}

fn array<'a>(v: &'a Value, path: &str, min: usize, max: usize) -> R<&'a [Value]> {
    let xs = v
        .as_array()
        .ok_or_else(|| format!("{path}: expected an array"))?;
    need(
        (min..=max).contains(&xs.len()),
        path,
        &format!("expected {min}..{max} elements"),
    )?;
    Ok(xs)
}

fn rows<'a>(v: &'a Value, key: &str, max: usize) -> R<&'a [Value]> {
    if let Some(xs) = v.get(key) {
        array(xs, key, 0, max)
    } else {
        Ok(&[])
    }
}

fn name<'a>(v: &'a Value, path: &str) -> R<&'a str> {
    let s = v.as_str().unwrap_or("");
    need(
        !s.trim().is_empty()
            && s.len() <= 128
            && !s.chars().any(char::is_control)
            && !matches!(s, "__proto__" | "constructor" | "prototype"),
        path,
        "expected a name of 1..128 bytes",
    )?;
    Ok(s)
}

fn id<'a>(v: &'a Value, path: &str) -> R<&'a str> {
    let s = name(v, path)?;
    need(
        s.len() <= 80
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        path,
        "expected a short actor or asset ID",
    )?;
    Ok(s)
}

fn unique<'a>(xs: &'a [Value], path: &str) -> R<Vec<&'a str>> {
    let mut names = BTreeSet::new();
    xs.iter()
        .map(|x| {
            let s = name(x, path)?;
            need(names.insert(s), path, "duplicate name")?;
            Ok(s)
        })
        .collect()
}

fn num(v: &Value, path: &str, min: f64, max: f64) -> R<f64> {
    if let Some(n) = v.as_f64()
        && n >= min
        && n <= max
        && n.is_finite()
    {
        return Ok(n);
    }
    Err(format!("{path}: expected a number in [{min}, {max}]"))
}

fn uint(v: &Value, path: &str, min: usize, max: usize) -> R<usize> {
    let n = num(v, path, min as f64, max as f64)?;
    need(n.fract() == 0.0, path, "expected an integer")?;
    Ok(n as usize)
}

fn flag(v: &Value, key: &str) -> R<bool> {
    match v.get(key) {
        Some(a) => a
            .as_bool()
            .ok_or_else(|| format!("{key}: expected a boolean")),
        None => Ok(false),
    }
}

fn scalar(v: &Value, key: &str, default: f64, min: f64, max: f64) -> R<f64> {
    match v.get(key) {
        Some(a) => num(a, key, min, max),
        None => Ok(default),
    }
}

fn count(v: &Value, key: &str, default: usize, min: usize, max: usize) -> R<usize> {
    match v.get(key) {
        Some(a) => uint(a, key, min, max),
        None => Ok(default),
    }
}

fn vecn<const N: usize>(v: &Value, path: &str, min: f64, max: f64) -> R<[f64; N]> {
    let mut out = [0.0; N];
    for (i, a) in array(v, path, N, N)?.iter().enumerate() {
        out[i] = num(a, path, min, max)?;
    }
    Ok(out)
}

fn vec_or<const N: usize>(
    v: &Value,
    key: &str,
    default: [f64; N],
    min: f64,
    max: f64,
) -> R<[f64; N]> {
    match v.get(key) {
        Some(a) => vecn(a, key, min, max),
        None => Ok(default),
    }
}

fn norm(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

fn quat(v: &Value, key: &str) -> R<[f64; 4]> {
    let q = vec_or(v, key, IDENTITY, -1.0, 1.0)?;
    need(
        (norm(&q) - 1.0).abs() < 0.001,
        key,
        "expected unit quaternion [x,y,z,w]",
    )?;
    Ok(q)
}

fn hash(v: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap()))
}

fn product(key: &str, v: &Value) -> Product {
    Product::new(key, JSON, serde_json::to_vec(v).unwrap())
}

fn actor(label: &str) -> &'static str {
    if label == "Performer" {
        "StandIn"
    } else {
        "Performer"
    }
}

fn standard_case(entities: Value, ticks: u32, calls: Value) -> Value {
    let mut case = json!({"seed": 1978, "ticks": ticks});
    case["entities"] = entities;
    case["calls"] = calls;
    case
}

pub fn preset(p: &str) -> R<Value> {
    Ok(match p {
        "guide" => serde_json::from_str(include_str!("guide.json")).unwrap(),
        "limb" => json!({
            "id": "arm",
            "kind": "rig",
            "version": 1,
            "joints": [
                {"name": "base", "position": [0, 1, 0]},
                {"name": "hinge", "parent": "base", "position": [0.28, 1.08, 0]},
                {"name": "tip", "parent": "hinge", "position": [0.56, 1, 0]}
            ],
            "chains": [
                {"id": "handle", "kind": "point", "nodes": ["base", "hinge", "tip"], "bend": [0, 1, 0]}
            ]
        }),
        "dialogue" => json!({
            "id": "hello",
            "version": 1,
            "kind": "speech",
            "duration": 1.25,
            "fps": 60,
            "cues": [
                [0.16, "MBP", 0.135],
                [0.32, "AA", 0.19],
                [0.51, "TL", 0.13, 0.9],
                [0.69, "OO", 0.18],
                [0.85, "MBP", 0.105],
                [1.02, "EE", 0.15]
            ]
        }),
        "cycles" => motion::preset(),
        "attention" => attention::preset(),
        _ => return Err("preset: choose guide, limb, dialogue, cycles or attention".into()),
    })
}

fn describe() -> Value {
    json!({
        "version": 1,
        "id": crate::schema::PLUGIN_ID,
        "methods": serde_json::from_str::<Value>(include_str!("tools.json")).unwrap(),
        "presets": {
            "guide": "16-joint biped with paired feet and palms",
            "limb": "three-node point chain",
            "dialogue": "overlapping visemes",
            "cycles": "two fitted landmark tracks",
            "attention": "weighted gaze with a reserved slot"
        },
        "documents": {
            "common": "{version:1,kind,id,...}. Start with animation.create({preset}) to inspect an editable example.",
            "rig": rig::schema(),
            "speech": speech::schema(),
            "motion": motion::schema(),
            "attention": attention::schema()
        },
        "source": {
            "limitBytes": MAX_DOC,
            "input": "files.source (JSON), or args.source for in-memory trials",
            "editing": "create may override id. edit takes patch and/or replace:[{path:[key,index,...],value}]. Merge objects, replace arrays, remove fields with null. Replace paths must exist. Use expectedSha256 from a previous report to check the source before editing.",
            "outputs": "create, edit and compile return source. validate returns a report."
        },
        "preview": {
            "case": "Generated smoke cases exercise Rig, Speech, and Motion entities directly against pe-animation.",
            "request": "Attention compile/probe returns a preview-only request with apply:false.",
            "binding": "Attach compiled components under PluginData['character-animation.<Component>'] and enable game.pluginConfigs['character-animation']."
        }
    })
}

// Normalize exact integer-valued numbers so round trips keep their SHA-256 fingerprint.
fn tidy(v: &mut Value, level: usize) -> R<()> {
    need(level <= 20, "document", "maximum nesting depth is 20")?;
    match v {
        Value::Number(n) if n.is_f64() => {
            let x = n.as_f64().unwrap();
            if x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_991.0 {
                *v = json!(x as i64);
            }
        }
        Value::Array(rows) => {
            for r in rows {
                tidy(r, level + 1)?;
            }
        }
        Value::Object(fields) => {
            for (key, f) in fields {
                need(
                    key.len() <= 128
                        && !matches!(key.as_str(), "__proto__" | "constructor" | "prototype"),
                    "document",
                    "invalid field name",
                )?;
                tidy(f, level + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn merge(dst: &mut Value, src: &Value, depth: usize) -> R<()> {
    let map = obj(src, "patch")?;
    need(depth <= 20, "patch", "maximum nesting depth is 20")?;
    if !dst.is_object() {
        *dst = json!({});
    }
    let out = dst.as_object_mut().unwrap();
    for (k, v) in map {
        if v.is_null() {
            out.remove(k);
        } else if v.is_object() {
            merge(out.entry(k).or_insert(Value::Null), v, depth + 1)?;
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    Ok(())
}

fn edit(src: &mut Value, args: &Value) -> R<()> {
    if let Some(p) = args.get("patch") {
        merge(src, p, 0)?;
    }
    for item in rows(args, "replace", 4096)? {
        keys(item, "replace", "path value")?;
        let mut at = &mut *src;
        for part in array(&item["path"], "replace.path", 1, 16)? {
            at = match part.as_str() {
                Some(k) => at.get_mut(k),
                None => at.get_mut(uint(part, "replace.path", 0, 65535)?),
            }
            .ok_or("replace.path: target does not exist")?;
        }
        *at = item
            .get("value")
            .ok_or("replace.value is required")?
            .clone();
    }
    Ok(())
}

fn read(data: &[u8], key: &str, cap: usize) -> R<Value> {
    need(data.len() <= cap, key, "input exceeds byte limit")?;
    serde_json::from_slice(data).map_err(|e| format!("{key}: {e}"))
}

pub fn handle(method: &str, args: &Value, files: &Files<'_>) -> Reply {
    let allowed = match method {
        "describe" => "",
        "create" => "source preset id patch",
        "edit" => "source expectedSha256 patch replace",
        "validate" | "compile" => "source",
        "probe" => {
            "source effector target time velocity facing style action mandatory pages distance segment path slope"
        }
        _ => return Err("unknown authoring method".into()),
    };
    keys(args, "args", allowed)?;
    need(
        files
            .keys()
            .all(|k| k == "source" || motion::INPUTS.contains(&k.as_str())),
        "files",
        "expected source, samples, samples2 through samples7",
    )?;
    if method == "describe" {
        need(files.is_empty(), "files", "describe takes no files")?;
        return Ok((describe(), vec![]));
    }
    let inline = args.get("source");
    let supplied = files.get("source");
    need(
        inline.is_none() || supplied.is_none(),
        "source",
        "supply exactly one source",
    )?;
    let mut src = if let Some(v) = supplied {
        read(v, "source", MAX_DOC)?
    } else if let Some(v) = inline {
        v.clone()
    } else if method == "create" {
        preset(name(&args["preset"], "preset")?)?
    } else {
        return Err("files.source is required".into());
    };
    obj(&src, "source")?;
    tidy(&mut src, 0)?;
    if method == "create" {
        need(
            args.get("preset").is_none() || inline.is_none() && supplied.is_none(),
            "create",
            "choose preset or source",
        )?;
        if let Some(k) = args.get("id") {
            src["id"] = k.clone();
        }
    }
    if method == "edit" {
        need(
            args.get("patch").is_some() || args.get("replace").is_some(),
            "edit",
            "supply patch or replace",
        )?;
        if let Some(v) = args.get("expectedSha256") {
            need(
                v.as_str() == Some(hash(&src).as_str()),
                "expectedSha256",
                "stale source",
            )?;
        }
    }
    if matches!(method, "create" | "edit") {
        edit(&mut src, args)?;
        tidy(&mut src, 0)?;
    }
    need(src["version"] == 1, "version", "expected version 1")?;
    let label = id(&src["id"], "id")?;
    let kind = name(&src["kind"], "kind")?;
    need(
        kind == "motion" || files.keys().all(|key| key == "source"),
        "samples",
        "only supported for motion",
    )?;
    let doc = product("source", &src);
    need(
        doc.data.len() <= MAX_DOC,
        "source",
        "document exceeds byte limit",
    )?;
    let sha = format!("{:x}", Sha256::digest(&doc.data));
    let probe = (method == "probe").then_some(args);
    let compile = method == "compile";
    let (mut report, mut products) = match kind {
        "rig" => rig::cook(&src, label, compile, probe),
        "speech" => speech::cook(&src, label, compile, probe, &sha),
        "motion" => motion::cook(
            &src,
            label,
            compile,
            probe,
            files,
            matches!(method, "create" | "edit"),
        ),
        "attention" => attention::cook(&src, compile, probe),
        _ => Err("kind: choose rig, speech, motion or attention".into()),
    }?;
    if compile || matches!(method, "create" | "edit") {
        products.insert(0, doc);
    }
    report["sourceSha256"] = json!(sha);
    report["id"] = json!(label);
    report["kind"] = json!(kind);
    report["version"] = json!(1);
    report["method"] = json!(method);
    Ok((report, products))
}
