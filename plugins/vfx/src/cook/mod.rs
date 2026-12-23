//! Native VFX effect compiler, preset library, validator, and authoring cooker.
//!
//! Core compilation (`compile_doc`, `preset_doc`, `preset_names`) has zero
//! authoring or GPU crate dependencies so `pe-vfx` can validate and compile
//! authored effects headlessly under default features. The full 26-method
//! authoring/profiling/baking pipeline is gated behind `#[cfg(feature = "author")]`.
#![allow(dead_code)]

use crate::engine as sim;
use crate::modules::{compiler, runtime as ir};
use crate::plan::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod appearance;
mod assets;
mod behavior;
mod birth;
mod fields;
pub mod graphics;
mod grid;
mod inheritance;
mod library;
mod lower;
mod presentation;
mod resolve;
mod response;
mod signals;
mod surfaces;

#[cfg(feature = "author")]
mod explain;
#[cfg(feature = "author")]
mod guide;
#[cfg(feature = "author")]
mod observe;
#[cfg(feature = "author")]
mod profile;
#[cfg(feature = "author")]
mod sheet;
#[cfg(feature = "author")]
mod visibility;

#[cfg(feature = "author")]
#[path = "../bake/tool.rs"]
pub(crate) mod bake;

use fields::*;

pub type Check<T> = Result<T, String>;
pub const JSON: &str = "application/json";
pub const RAW: &str = "application/octet-stream";

/// Native replacement for the legacy Wasm `sdk/authoring::Files` map.
pub type Files = BTreeMap<String, Vec<u8>>;

/// Binary or JSON artifact emitted by an authoring cook command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub mime: String,
    pub data: Vec<u8>,
}

impl Product {
    pub fn new(id: &str, mime: &str, data: Vec<u8>) -> Self {
        Self {
            id: id.into(),
            mime: mime.into(),
            data,
        }
    }
}

pub type Reply = Check<(Value, Vec<Product>)>;

/// Compiled runtime bundle returned by `compile_doc` (works in `default = []`).
#[derive(Clone)]
pub struct CompiledEffect {
    pub source: Value,
    pub plan: Box<Plan>,
    pub presentation: Vec<u8>,
    pub surfaces: Vec<u8>,
    pub bank: graphics::Bank,
    pub report: Value,
    pub emitter_names: Vec<String>,
    pub param_slots: BTreeMap<String, u32>,
}

impl CompiledEffect {
    /// Names everything that the simulation and the renderer take from the effect.
    pub fn hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        for part in [self.plan.encoded(), &self.presentation, &self.surfaces, &self.bank.forms, &self.bank.atlas] {
            h.update(part);
        }
        *h.finalize().as_bytes()
    }
}

pub(crate) fn projection() -> Value {
    serde_json::from_str(include_str!("../graph.json")).expect("versioned VFX graph")
}

/// The same data in one form. A document that went through a script may come back with its fields in another
/// order and with 1 in place of 1.0.
pub(crate) fn canonical(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let sorted: std::collections::BTreeMap<_, _> = map.iter().collect();
            sorted
                .into_iter()
                .map(|(k, v)| (k.clone(), canonical(v)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        }
        Value::Array(list) => list.iter().map(canonical).collect(),
        Value::Number(n) if n.is_f64() => {
            let x = n.as_f64().unwrap();
            if x.fract() == 0.0 && x.abs() < 9e15 {
                json!(x as i64)
            } else {
                v.clone()
            }
        }
        _ => v.clone(),
    }
}

pub(crate) fn digest(v: &Value) -> String {
    crate::sha256::hex(&serde_json::to_vec(&canonical(v)).unwrap())
}

pub(crate) fn key(s: &str) -> u32 {
    s.bytes()
        .fold(2166136261, |a, c| (a ^ u32::from(c)).wrapping_mul(16777619))
}

pub fn preset_names() -> Vec<&'static str> {
    assets::preset_names()
}

pub fn preset_doc(label: &str) -> Check<Value> {
    assets::preset(label)
}

pub fn describe_summary() -> Value {
    assets::describe()
}

/// Compile an authored effect JSON document (single effect or composed library)
/// into a deterministic `Plan` + GPU presentation/surface tables.
pub fn compile_doc(doc: &Value, files: &Files) -> Check<CompiledEffect> {
    let mut doc = doc.clone();
    if doc.get("format").is_some() {
        if doc["format"] != "vfx.asset/1"
            || doc["compatibility"] != "0.1"
            || doc["digest"] != digest(&doc["effect"])
        {
            return Err("unsupported library format, version or dependency digest".into());
        }
        doc = doc["effect"].take();
    }
    obj(&doc, "effect")?;
    doc.as_object_mut()
        .unwrap()
        .entry("schema")
        .or_insert(json!(1));
    resolve::include(&mut doc, files)?;
    let system = lower::compile(&doc).map_err(|e| format!("effect {}: {e}", doc["id"]))?;
    let mut report = system.report(&doc);
    let bank = graphics::compile(&doc, &mut report)?;
    let mut products = Vec::new();
    presentation::product(&system, &mut report, &mut products);
    surfaces::product(&system, &mut report, &mut products);
    let presentation = products
        .iter()
        .find(|p| p.id == "presentation")
        .map(|p| p.data.clone())
        .unwrap_or_default();
    let surfaces = products
        .iter()
        .find(|p| p.id == "surfaces")
        .map(|p| p.data.clone())
        .unwrap_or_default();
    Ok(CompiledEffect {
        source: doc,
        plan: system.plan,
        presentation,
        surfaces,
        bank,
        report,
        emitter_names: system.names,
        param_slots: system.params,
    })
}

pub(crate) struct System {
    surfaces: BTreeMap<usize, surfaces::Filter>,
    display: BTreeMap<usize, ir::Program>,
    grids: BTreeMap<usize, grid::Grid>,
    variants: resolve::Variants,
    pub(crate) plan: Box<Plan>,
    usage: BTreeMap<String, Value>,
    resources: Vec<Value>,
    members: Vec<Value>,
    definitions: Value,
    params: BTreeMap<String, u32>,
    names: Vec<String>,
    programs: BTreeMap<String, u32>,
    modules: Vec<Value>,
    info: Vec<Value>,
    curves: Vec<Value>,
    warnings: Vec<Value>,
    slots: u32,
}

impl System {
    fn member(&self, a: &Value) -> Check<(u32, u32)> {
        Ok(if self.members.is_empty() {
            if a.get("member").is_some() {
                return Err("member requires a linked effect library".into());
            }
            (0, self.plan.seed)
        } else {
            let member = string(a, "member")?;
            let row = self
                .members
                .iter()
                .find(|r| r["id"] == member)
                .ok_or_else(|| format!("unknown effect member {member}"))?;
            (key(member), uint(row, "seed", 0, 0, u32::MAX)?)
        })
    }
    fn lookup(&self, name: &str) -> Check<u32> {
        self.params
            .get(name)
            .copied()
            .map(|v| v + 1)
            .ok_or_else(|| format!("undeclared parameter {name:?}"))
    }
    fn emitter(&self, id: &str) -> Check<u32> {
        self.names
            .iter()
            .position(|s| s == id)
            .map(|v| v as u32)
            .ok_or_else(|| format!("unknown child emitter {id:?}"))
    }
    fn data(&self) -> Vec<u8> {
        self.plan.encoded().to_vec()
    }
    fn report(&self, doc: &Value) -> Value {
        let params = self
            .params
            .iter()
            .map(|(name, i)| {
                let p = self.plan.params[*i as usize];
                let mut row = json!({
                    "id": name,
                    "key": p.key,
                    "slot": i,
                    "default": p.default,
                    "min": p.min,
                    "max": p.max,
                    "unit": self.definitions[name]["unit"],
                    "binding": self.definitions[name].get("binding").cloned().unwrap_or(json!("manual")),
                    "changes": self.usage.get(name),
                    "effect": self.plan.param_members[*i as usize],
                    "declaration": self.definitions[name]
                });
                if named(p.kind) {
                    row["choices"] = Value::Array(
                        self.plan
                            .names(*i as usize)
                            .iter()
                            .enumerate()
                            .map(|(ordinal, tag)| {
                                json!({
                                    "name": self.definitions[name]["values"][ordinal],
                                    "key": tag[0],
                                    "ordinal": ordinal
                                })
                            })
                            .collect(),
                    );
                }
                row
            })
            .collect::<Vec<_>>();
        let mut warnings = self.warnings.clone();
        let mut upper = 0u32;
        let mut casts = BTreeMap::new();
        for (i, label) in self.names.iter().enumerate() {
            let e = &self.plan.emitters[i];
            let n = e.modules[..e.module_count as usize]
                .iter()
                .filter(|m| m.op == op::COLLIDE && m.mode & SCENE != 0)
                .count() as u32;
            if n != 0 {
                upper += n * e.capacity;
                casts.insert(label, n * e.capacity);
            }
        }
        if upper > sim::MAX_CASTS {
            warnings.push(json!({
                "rule": "scene.castLimit",
                "path": "emitters",
                "upperBound": upper,
                "perTick": sim::MAX_CASTS,
                "basis": "occupied pool slots × scene contact modules, shared across instances",
                "measure": "Inspect stats.sceneCasts and stats.castLimited for each emitter."
            }));
        }
        let mut graph = projection();
        let bound = !self.surfaces.is_empty();
        graph["selection"] = json!({
            "product": "surfaces",
            "bound": bound,
            "materialIdBytesPerPixelIfSpecialized": if bound { 4 } else { 0 },
            "scope": "One compiled input. See renderer allocations for actual shared scene images."
        });
        json!({
            "id": doc["id"],
            "schema": 1,
            "digest": digest(doc),
            "seed": self.plan.seed,
            "key": self.plan.key,
            "seedPolicy": doc.get("seedPolicy").cloned().unwrap_or(json!("instance")),
            "quality": doc.get("quality").cloned().unwrap_or(json!("adaptive")),
            "declaredBounds": doc["bounds"],
            "stepHz": 60,
            "units": {"distance": "m", "time": "s", "color": "linear", "up": "+Y"},
            "resources": self.resources,
            "members": self.members,
            "planVersion": self.plan.version(),
            "integrator": "semi-implicit Euler",
            "slots": self.slots,
            "slotLimit": SLOTS,
            "budget": {
                "graph": graph,
                "instances": sim::INSTANCES,
                "stateBytes": size_of::<sim::State>(),
                "configBytes": self.plan.encoded_len(),
                "channelBytes": SLOTS * 64,
                "activeBytes": self.slots * 64,
                "events": sim::EVENT_GROUPS,
                "birthsPerTick": sim::BIRTH_BUDGET,
                "spawnProgramCreditsPerTick": sim::SPAWN_CREDITS,
                "drawSlots": SLOTS,
                "sceneCasts": {"upperBound": upper, "perTick": sim::MAX_CASTS, "byEmitter": casts}
            },
            "emitters": self.info,
            "parameters": params,
            "modules": self.modules,
            "curves": self.curves,
            "warnings": warnings
        })
    }
}

fn json_file(name: &str, v: &Value) -> Product {
    Product::new(name, JSON, serde_json::to_vec(v).unwrap())
}

#[cfg(feature = "author")]
pub fn execute(method: &str, args: &Value, files: &Files) -> Reply {
    if method == "resource" {
        return resolve::resource(args, files);
    }
    if method == "describe" {
        return Ok((guide::describe(args)?, vec![]));
    }
    if method == "list" {
        return Ok((assets::describe(), vec![]));
    }
    let mut doc = if method == "compose" {
        library::compose(args, files)?
    } else {
        assets::document(method, args, files)?
    };
    let mut revision = None;
    if method == "rebase" {
        let (merged, decision) = inheritance::rebase(&doc, args, files)?;
        if decision["applicable"] != true {
            return Ok((
                json!({"id": doc["id"], "digest": digest(&doc), "merge": decision}),
                vec![],
            ));
        }
        doc = merged;
        revision = Some(decision);
    }
    resolve::include(&mut doc, files)?;
    graphics::include(&mut doc, files)?;
    let mut system = lower::compile(&doc).map_err(|e| format!("effect {}: {e}", doc["id"]))?;
    let mut report = system.report(&doc);
    if method == "visibility" {
        visibility::select(&mut system, args, &mut report)?;
    }
    let mut products = vec![
        json_file("source", &doc),
        Product::new("config", RAW, system.data()),
    ];
    graphics::compile(&doc, &mut report)?;
    presentation::product(&system, &mut report, &mut products);
    surfaces::product(&system, &mut report, &mut products);
    match method {
        "compose" | "create" | "validate" | "derive" | "patch" | "flatten" => {}
        "read" => report["source"] = doc.clone(),
        "sample" => report["samples"] = observe::sample(&system, args)?,
        "previewDisplay" => report["displaySample"] = presentation::sample(&system, args)?,
        "previewBirth" => report["birthSample"] = birth::sample(&system, args)?,
        "inspect" => report["query"] = profile::request(&system, args)?,
        "profile" => report["diagnostics"] = profile::read(&system, args)?,
        "explain" if args.get("observation").is_some() => {
            let d = profile::read(&system, args)?;
            report["explanation"] = explain::observed(&system, args, &d)?;
            report["diagnostics"] = d;
        }
        "rebase" => report["merge"] = revision.unwrap(),
        "report" | "explain" | "baseline" | "check" => {
            report["measurement"] = observe::measure(&system, args)?;
            if method == "baseline" {
                products.push(json_file("baseline", &report))
            }
            if method == "check" {
                report["comparison"] = assets::check(&report, args, files)?
            }
        }
        "bake" | "clip" => {
            bake::execute(method, args, files, &doc, &system, &mut report, &mut products)?
        }
        "sheet" | "visibility" => report["preview"] = sheet::schedule(&system, args)?,
        "diff" => report["changes"] = assets::diff(&doc, files)?,
        "publish" => products.push(json_file("asset", &assets::package(&doc, &report))),
        _ => return Err(format!("unknown authoring method {method}")),
    }
    Ok((report, products))
}

#[cfg(all(test, feature = "author"))]
mod tests;
#[cfg(all(test, feature = "author"))]
mod birth_tests;
#[cfg(all(test, feature = "author"))]
mod choice_tests;
#[cfg(all(test, feature = "author"))]
mod force_tests;
#[cfg(all(test, feature = "author"))]
mod grid_tests;
#[cfg(all(test, feature = "author"))]
mod presentation_tests;
#[cfg(all(test, feature = "author"))]
mod response_tests;
#[cfg(all(test, feature = "author"))]
mod signal_tests;
#[cfg(all(test, feature = "author"))]
mod surface_tests;
#[cfg(all(test, feature = "author"))]
mod visibility_tests;
