//! Parts that others wrote. A library is a program too. It declares entries
//! with typed parameters, and a recipe asks for it with `use("stock@1")`.
//!
//! The same names, limits and faults apply as in a recipe, so a library can
//! reach nothing that a recipe cannot. It runs in the same program, before the
//! recipe's own lines, and only when the recipe names it.
use super::{Run, launch, source::Source};
use crate::kernel::{
    doc::Doc,
    fault::{Fault, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

pub const MAX_LIBRARY: usize = 128 * 1024;
/// The library that comes with the modeler.
const STOCK: &str = include_str!("../../../library/stock.psy");

/// One version of a library, as a recipe sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub id: String,
    pub version: String,
    pub source: String,
}
/// What a library says about itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Header {
    pub id: String,
    pub version: String,
    pub license: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub about: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// `type` is number, text, boolean or material. The rest are `value`, the
    /// default, and `min`, `max`, `whole`, `options` and `about`.
    #[serde(default)]
    pub params: BTreeMap<String, Map<String, Value>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub header: Header,
    pub entries: BTreeMap<String, Entry>,
}

/// The library every recipe can use.
pub fn stock() -> &'static Library {
    static IT: OnceLock<Library> = OnceLock::new();
    IT.get_or_init(|| {
        let header = catalog(STOCK, &[]).map(|c| c.header).unwrap_or_default();
        Library { id: header.id, version: header.version, source: STOCK.into() }
    })
}

/// Read a library's text: what it is and what it offers. `shelf` holds the
/// libraries it uses itself.
pub fn catalog(source: &str, shelf: &[Library]) -> Result<Catalog> {
    if source.len() > MAX_LIBRARY {
        return Err(Fault::new("library_too_long", format!("The library is {} bytes. It may be at most {MAX_LIBRARY}.", source.len()))
            .fix("Split it into two libraries."));
    }
    // Its name is only known once it has run.
    let own = Library { id: "#new".into(), version: "0".into(), source: source.into() };
    let all: Vec<Library> = shelf.iter().chain([&own]).cloned().collect();
    let found = launch("", &Map::new(), &all, true)?.0;
    let row = found.as_array().and_then(|l| l.iter().find(|l| l["id"] == "#new")).cloned().unwrap_or_default();
    let header: Header = serde_json::from_value(row["header"].clone()).map_err(|_| {
        Fault::new("library_unnamed", "A library starts by saying what it is.")
            .fix("library(\"brackets\", { version: \"1.0.0\", license: \"MIT\" })")
    })?;
    let numbers = header.version.split('.').filter(|n| n.parse::<u32>().is_ok()).count();
    if numbers != 3 || header.version.split('.').count() != 3 {
        return Err(Fault::new("library_version", format!("\"{}\" is not a version. It has three numbers.", header.version)).fix("version: \"1.0.0\""));
    }
    let entries: BTreeMap<String, Entry> = serde_json::from_value(row["entries"].clone())
        .map_err(|e| Fault::new("library_broken", format!("An entry of this library cannot be read: {e}.")).fix("tags: [\"fastener\"], about: \"One sentence\""))?;
    if entries.is_empty() {
        return Err(Fault::new("library_empty", "The library has no entries.").fix("entry(\"peg\", { about: \"A round peg\" }, () => cylinder(0.005, 0.04))"));
    }
    Ok(Catalog { header, entries })
}

/// The libraries a recipe asks for, as written, and the line of each.
pub fn uses(source: &str) -> Vec<(String, u32)> {
    let text = Source::new(source);
    let mut out: Vec<(String, u32)> = vec![];
    for (at, name, line) in text.calls("use") {
        if at && !out.iter().any(|o| o.0 == name) {
            out.push((name, line));
        }
    }
    out
}
/// The same library with only the entries that `keep` names. Everything else
/// at its top level stays, since entries may share it.
pub fn trim(source: &str, keep: &BTreeSet<String>) -> String {
    let text = Source::new(source);
    let mut out = String::new();
    let mut from = 0;
    for (range, name) in text.entries() {
        if !keep.contains(&name) {
            out += &source[from..range.start];
            from = range.end;
        }
    }
    out += &source[from..];
    out
}

/// Two trimmed copies of one library as one copy with the entries of both.
pub fn join(one: &str, other: &str) -> String {
    let mut out = one.to_owned();
    let have: BTreeSet<String> = Source::new(one).entries().into_iter().map(|e| e.1).collect();
    for (range, name) in Source::new(other).entries() {
        if !have.contains(&name) {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out += &other[range];
        }
    }
    out
}

/// [`super::program`] with other libraries than the one built in.
pub fn program_with(source: &str, params: &Map<String, Value>, shelf: &[Library]) -> Result<Run> {
    launch(source, params, shelf, false).map(|(_, run)| run.expect("a recipe run has a document"))
}
/// A document from one entry alone, for its picture.
pub fn sample(library: &Library, shelf: &[Library], entry: &str, values: &Map<String, Value>) -> Result<Doc> {
    let all: Vec<Library> = shelf.iter().filter(|l| l.id != library.id).chain([library]).cloned().collect();
    // Text and numbers as JSON are also valid code.
    let source = format!("part({}, use({})[{}]({}))", quoted(entry), quoted(&library.id), quoted(entry), Value::Object(values.clone()));
    program_with(&source, &Map::new(), &all).map(|r| r.doc)
}
fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}
