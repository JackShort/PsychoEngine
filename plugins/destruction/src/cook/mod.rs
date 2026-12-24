//! Pure assembly & solid-fracture cooker ported from `plugins/destruction/cook/`.
//! Compiles box assemblies and closed convex triangle shells into validated bindings,
//! exact convex/compound colliders, per-piece indexed surfaces, and one-tick probes.

use crate::sets::{Edge, PartSet};
use crate::{B, DEBRIS_PALETTE, MAX_BONDS, MAX_DEBRIS_PALETTE, MAX_PARTS, MAX_POOL, N, P};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub mod author;
pub mod compound;
pub mod fracture;
pub mod geometry;
pub mod graph;
pub mod hull;
pub mod package;
pub mod presentation;
pub mod recipe;
pub mod solid;
pub mod surface;
pub mod wreck;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod wide_tests;

pub type Result<T> = std::result::Result<T, String>;
pub type Files<'a> = BTreeMap<String, &'a [u8]>;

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

pub type Reply = Result<(Value, Vec<Product>)>;

type V = [f64; 3];
type Q = [f64; 4];
const ZERO: V = [0.0; 3];
const UNIT: Q = [0.0, 0.0, 0.0, 1.0];
/// Room for a source at the ceilings of one assembly, with every join written out.
const MAX_SOURCE: usize = 64 * 1024 * 1024;

fn require(check: bool, why: &str) -> Result<()> {
    if check { Ok(()) } else { Err(why.to_owned()) }
}

fn check_keys(obj: &Value, allowed: &[&str], path: &str) -> Result<()> {
    let row = obj
        .as_object()
        .ok_or_else(|| format!("{path} expects an object"))?;
    for name in row.keys() {
        if !allowed.contains(&name.as_str()) {
            return Err(format!("{path}.{name} is unknown"));
        }
    }
    Ok(())
}

fn id(v: &Value, path: &str) -> Result<String> {
    let name = v.as_str().unwrap_or("");
    require(
        !name.is_empty()
            && name.len() <= 56
            && name.as_bytes()[0].is_ascii_alphabetic()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            && !matches!(
                name,
                "constructor" | "prototype" | "toString" | "valueOf" | "hasOwnProperty" | "toJSON"
            ),
        &format!("{path} expects a simple identifier with 1 to 56 ASCII characters"),
    )?;
    Ok(name.to_owned())
}

fn number(n: &Value, path: &str, lo: f64, hi: f64) -> Result<f64> {
    n.as_f64()
        .filter(|v| v.is_finite() && (lo..=hi).contains(v))
        .ok_or_else(|| format!("{path} expects a finite number in [{lo},{hi}]"))
}

fn uint(obj: &Value, k: &str, lo: u32, hi: u32, default: u32) -> Result<u32> {
    match obj.get(k) {
        None => Ok(default),
        Some(n) => n
            .as_u64()
            .and_then(|x| u32::try_from(x).ok())
            .filter(|v| (lo..=hi).contains(v))
            .ok_or_else(|| format!("{k} expects an integer in [{lo},{hi}]")),
    }
}

fn field(obj: &Value, k: &str, lo: f64, hi: f64, default: f64) -> Result<f64> {
    obj.get(k)
        .map(|v| number(v, k, lo, hi))
        .unwrap_or(Ok(default))
}

fn flag(obj: &Value, k: &str, default: bool) -> Result<bool> {
    obj.get(k)
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| format!("{k} expects true or false"))
        })
        .unwrap_or(Ok(default))
}

fn array<'a>(v: &'a Value, path: &str, lo: usize, hi: usize) -> Result<&'a [Value]> {
    v.as_array()
        .filter(|row| (lo..=hi).contains(&row.len()))
        .map(Vec::as_slice)
        .ok_or_else(|| format!("{path} expects {lo} to {hi} values"))
}

fn optional<'a>(obj: &'a Value, k: &str, hi: usize) -> Result<&'a [Value]> {
    if let Some(a) = obj.get(k) {
        array(a, k, 0, hi)
    } else {
        Ok(&[])
    }
}

fn vector(v: &Value, path: &str, lo: f64, hi: f64) -> Result<V> {
    let list = array(v, path, 3, 3)?;
    let mut out = [0.0; 3];
    for i in 0..3 {
        out[i] = number(&list[i], path, lo, hi)?;
    }
    Ok(out)
}

fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

fn digest(v: &Value) -> String {
    format!("{:x}", Sha256::digest(bytes(v)))
}

fn tag(x: &Value) -> u32 {
    let h = Sha256::digest(bytes(x));
    u32::from_be_bytes(h[0..4].try_into().unwrap()).max(1)
}

fn product(id: &str, v: &Value) -> Product {
    Product::new(id, "application/json", bytes(v))
}

fn assemble(method: &str, args: &Value, files: &Files<'_>) -> Reply {
    let source = author::request(method, args, files)?;
    let hash = digest(&source);
    let assembly = recipe::read(&source)?;
    let base = graph::layout(&assembly, &[])?;
    let mut products = vec![product("source", &source)];
    let mut output = if source["collision"] == "compound" {
        let plan = hull::Plan::new(&assembly, &base, "compound")?;
        let mut prepared = package::compile_with_plan(&assembly, &base, &hash, Some(&plan))?;
        plan.summarize(&mut prepared)?;
        prepared
    } else {
        package::compile(&assembly, &base, &hash)?
    };
    let report = &mut output.report;
    match method {
        "inspect" => {
            let name = id(&args["part"], "part")?;
            let index = assembly
                .parts
                .iter()
                .position(|p| p.name == name)
                .ok_or("Unknown part")?;
            let p = &assembly.parts[index];
            report["part"] = json!({"id":p.name,"key":p.key,"material":p.profile,"profile":p.physics,"origin":p.origin,
                "centre":p.centre,"size":p.size,"volumeM3":p.volume,"massKg":p.mass,
                "path":base.summary["paths"][&name],
                "joins":assembly.joins.iter().filter(|j|j.edge.contains(&index))
                    .map(|j|&j.value).collect::<Vec<_>>(),
                "responses":assembly.joins.iter().filter(|j|j.edge.contains(&index))
                  .map(|j|json!({"id":j.label,"key":j.key,"material":j.material,
                    "profile":j.physics,"origin":j.origin,"strength":j.strength,
                    "thresholdSource":if j.value.get("threshold").is_some(){format!("join/{}",j.label)}
                      else{j.origin["resistance"].as_str().unwrap().to_owned()}})).collect::<Vec<_>>()});
        }
        "connections" => {
            let failed = optional(args, "failed", MAX_BONDS)?;
            let new = graph::layout(&assembly, failed)?;
            report["projection"] = new.summary;
            report["missingOwners"] = json!(
                new.loose
                    .iter()
                    .filter(|m| !base.slots.contains(m))
                    .collect::<Vec<_>>()
            );
            report["joins"] = json!(
                assembly
                    .joins
                    .iter()
                    .map(|j| json!({
                "id":j.label,"key":j.key,"mask":j.written(assembly.parts.len()),"strength":j.strength,
                "area":j.value["area"],"point":j.centre,"material":j.material}))
                    .collect::<Vec<_>>()
            );
        }
        "compile" | "prepare" => {
            products.push(product("recipe", &package::recipe(&assembly, &source)));
            if method == "compile" {
                report["bindingBytes"] = json!(bytes(&output.binding).len());
                products.push(product("binding", &output.binding));
                products.push(product("probe", &output.case));
            } else {
                products.push(product("proxies", &output.binding["publication"]));
            }
        }
        "validate" | "create" | "edit" | "fracture" => (),
        _ => return Err("Unknown assembly tool".into()),
    }
    Ok((output.report, products))
}

pub fn handle(method: &str, args: &Value, files: &Files<'_>) -> Reply {
    match method {
        "inspectSolid" | "compileSolid" => surface::cook(method, args, files),
        "describe" => {
            check_keys(args, &[], "args")?;
            require(files.is_empty(), "describe takes no files")?;
            let methods: Value = serde_json::from_str(include_str!("tools.json")).unwrap();
            let description = json!({"version":1,"methods":methods,"presets":["lintel","wall","rail","free"],
                "exampleSource":author::preset("lintel")?,"materials":author::presets(),
                "units":{"length":"m","mass":"kg","velocity":"m/s","spin":"rad/s","density":"kg/m3","rate":"joins/tick"},
                "limits":{"parts":MAX_PARTS,"joins":MAX_BONDS,"bodies":MAX_POOL,"documentBytes":MAX_SOURCE,"axes":[0,1,2]},
                "looseGroups":{"poolLimit":"Bodies to prepare. By default up to 64 connected sets for at most 32 parts. A wider assembly gets one body for each part and for each of its clusters.",
                  "clusters":"Named groups that can fall as one body, whatever the pool limit leaves out.",
                  "split":"Divide a loose group without a body of its own between smaller bodies. Without it such a break is refused."},
                "assemblyCollision":{"default":"bounds","policies":["bounds","compound"],
                  "compound":"Preserve openings using one convex child per member in a shared mass frame."},
                "compoundLimits":{"solids":256,"vertices":16384,"triangles":32768,"extentMetres":10000},
                "recipe":"Use inspectSolid or compileSolid on a convex mesh. The geometry CLI supports arbitrary solid shells and relief.",
                "exampleSolid":surface::preset(),
                "effects":presentation::guide(),
                "runtime":{"motion":["snapshot","query"],"defaultMotion":"snapshot",
                    "query":"Use with play.sdk.actorView: none or a partial actor view. Query ownerMotion at handoffs.",
                    "body":{"appliesTo":"dynamic owners only","flags":["canSleep","terrain","lockRotation","ccd"],
                        "limits":{"linearDamping":[0,1000],"angularDamping":[0,1000],"gravityScale":[-100,100],"buoyancy":[0,100]}}},
                "solidPatterns":["planes","masonry","voronoi","radial","clustered","directional"],
                "solids":{
                  "input":"Optional closed outward convex mesh with positions, flat indices, UVs and normals per vertex and one material per triangle. Keep seams split. Fitted metres.",
                  "sampleMesh":solid::stone(),
                  "collision":{"default":"auto","policies":["innerBox","convex","auto","compound"],
                    "compound":"Require a closed convex child per occupied cell. Holes are preserved in multi-cell owners.",
                    "innerBox":"Conservative interior box fit. Read coverage for each owner.",
                    "convex":"Require exact closed geometry for every owner. Requires host convex shape support.",
                    "auto":"Keep a box for non-convex owners and report the reason. Requires host convex shape support."},
                  "sourceAsset":"Pass the mesh of the model in metres, fitted to the size it has in the scene.",
                  "products":{"source":"Editable solid recipe","geometry":"Mass, interfaces and prepared owner shapes","binding":"Public runtime controller","surfaces":"Per-piece indexed geometry with inner and outer material slots","probe":"Isolated one-tick body check"},
                  "limits":{"triangles":512,"surfaceTriangles":65536,"surfaceTrianglesPerPiece":2048,"surfaceAssets":96,"surfaceAssetsPerPiece":3,"verticesPerConvexBody":256,"selectionPieces":256}
                },
                "compile":"Put the returned records on the entities under PluginData. Pass the controller to destructionControl in the game script."});
            Ok((
                description.clone(),
                vec![product("reference", &description)],
            ))
        }
        "material" => {
            check_keys(args, &["name", "properties"], "args")?;
            require(files.is_empty(), "material takes no files")?;
            let name = id(&args["name"], "material")?;
            let p = author::resolve(&name, args.get("properties"))?;
            let mut paths = json!({});
            for k in p.as_object().unwrap().keys() {
                paths[k] = if args["properties"].get(k).is_some() {
                    json!("overrides")
                } else {
                    json!(format!("preset/{name}"))
                };
            }
            let material = json!({"preset":name,"values":p,"origin":paths});
            Ok((material.clone(), vec![product("material", &material)]))
        }
        "validate" => match assemble(method, args, files) {
            Ok(ok) => Ok(ok),
            Err(error) => {
                let r = json!({"ok":false,"issue":error});
                Ok((r.clone(), vec![product("validation", &r)]))
            }
        },
        _ => assemble(method, args, files),
    }
}
