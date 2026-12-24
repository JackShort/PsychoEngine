//! Which text stands behind `use("stock@1")`. A library comes with the engine
//! or in a kit, and a model keeps its own copy of what it used. So an old
//! revision builds the same model after the library has moved on, and a newer
//! version only comes in when somebody asks for it.
use super::{explain, graft::unknown};
use engine::error::{Args, Fault};
use anyhow::{Context, Result, ensure};
use crate::kernel::recipe::library::{self, Catalog, Library};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Mutex, OnceLock},
};
use world::Project;

/// The kit field that holds a library.
pub const FIELD: &str = "models";
/// How many libraries one recipe can reach, through other libraries too.
const MOST: usize = 16;

/// What a model keeps of a library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Pin {
    pub version: String,
    pub license: String,
    /// Of the whole library, to know it again.
    pub digest: String,
    /// The entries the model uses, and what they share.
    pub source: String,
}
pub type Pins = BTreeMap<String, Pin>;

/// Libraries a caller wants to move to the newest version.
pub enum Update {
    Named(Vec<String>),
    All,
}
impl Update {
    pub fn read(a: &Value) -> Result<Self> {
        Ok(match a.get("update") {
            None | Some(Value::Bool(false)) => Self::Named(vec![]),
            Some(Value::Bool(true)) => Self::All,
            Some(Value::String(one)) => Self::Named(vec![one.clone()]),
            Some(v) => Self::Named(serde_json::from_value(v.clone()).map_err(|_| {
                Fault(json!({"code":"bad_update","message":"update is true or a list of library names.","fix":"update: [\"stock\"]"}))
            })?),
        })
    }
    fn wants(&self, id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Named(list) => list.iter().any(|l| l == id),
        }
    }
}

struct Book {
    license: String,
    digest: String,
    /// Only the entries an older build used.
    part: bool,
    /// Another version is there for `update`.
    newer: Option<String>,
}
/// The libraries of one recipe.
#[derive(Default)]
pub struct Shelf {
    pub books: Vec<Library>,
    facts: BTreeMap<String, Book>,
}

pub fn order(version: &str) -> [u32; 3] {
    let mut parts = version.split('.').map(|p| p.parse().unwrap_or(0));
    std::array::from_fn(|_| parts.next().unwrap_or(0))
}
fn fits(version: &str, want: Option<&str>) -> bool {
    want.is_none_or(|w| w == version || version.split('.').next() == Some(w))
}

/// Libraries a project can use now. A kit of the same name goes before ours.
pub fn available(p: &Project) -> BTreeMap<String, (Library, String)> {
    let stock = library::stock();
    let mut out = BTreeMap::from([(stock.id.clone(), (stock.clone(), license(stock)))]);
    for (id, kit) in &p.kits {
        if let Some(source) = kit[FIELD]["source"].as_str() {
            let own = Library { id: id.clone(), version: kit.opt("version").unwrap_or_default().into(), source: source.into() };
            out.insert(id.clone(), (own, kit.opt("license").unwrap_or_default().into()));
        }
    }
    out
}
fn license(l: &Library) -> String {
    catalog(l, &[]).map(|c| c.header.license).unwrap_or_default()
}

/// Everything a recipe asks for, and what those libraries ask for in turn.
pub fn gather(p: &Project, source: &str, pins: &Pins, update: &Update) -> Result<Shelf> {
    let there = available(p);
    let mut out = Shelf::default();
    let mut open: Vec<(String, u32, String)> = library::uses(source).into_iter().map(|(name, line)| (name, line, String::new())).collect();
    while let Some((spec, line, by)) = open.pop() {
        let (id, want) = spec.split_once('@').map_or((spec.as_str(), None), |(id, v)| (id, Some(v)));
        if let Some(have) = out.books.iter().find(|b| b.id == id) {
            ensure!(fits(&have.version, want), "{by} asks for {spec}, but {id} {} is already in use", have.version);
            continue;
        }
        let now = there.get(id).filter(|(l, _)| fits(&l.version, want));
        let pin = pins.get(id).filter(|k| fits(&k.version, want) && !(update.wants(id) && now.is_some()));
        let at = |mut fault: Value| {
            if by.is_empty() { fault["line"] = json!(line) } else { fault["library"] = json!(by) }
            anyhow::Error::from(Fault(fault))
        };
        let (book, facts) = match (pin, now) {
            (Some(k), now) => {
                let same = now.filter(|(l, _)| world::digest(l.source.as_bytes()) == k.digest);
                let source = same.map_or_else(|| k.source.clone(), |(l, _)| l.source.clone());
                let newer = there.get(id).filter(|(l, _)| order(&l.version) > order(&k.version)).map(|(l, _)| l.version.clone());
                (
                    Library { id: id.into(), version: k.version.clone(), source },
                    Book { license: k.license.clone(), digest: k.digest.clone(), part: same.is_none(), newer },
                )
            }
            (None, Some((l, license))) => {
                (l.clone(), Book { license: license.clone(), digest: world::digest(l.source.as_bytes()), part: false, newer: None })
            }
            (None, None) => {
                let names: Vec<String> = there.values().map(|(l, _)| format!("{}@{}", l.id, l.version)).collect();
                return Err(match there.get(id) {
                    Some((l, _)) => at(json!({"code":"library_version","message":format!("The recipe asks for {spec}. This project has {id} {}.", l.version),
                        "fix":format!("use(\"{id}@{}\")", order(&l.version)[0])})),
                    None => {
                        let close = crate::kernel::fault::nearest(id, there.keys().map(String::as_str));
                        at(json!({"code":"unknown_library","message":format!("There is no library `{id}` in this project. There is {}.", names.join(", ")),
                            "fix":close.map_or_else(|| format!("Install {id} with kit.apply, or look through model.parts."), |c| format!("use(\"{c}@{}\")", order(&there[c].0.version)[0]))}))
                    }
                });
            }
        };
        ensure!(out.books.len() < MOST, "a recipe can use at most {MOST} libraries");
        open.extend(library::uses(&book.source).into_iter().map(|(name, line)| (name, line, book.id.clone())));
        out.books.push(book);
        out.facts.insert(id.to_owned(), facts);
    }
    Ok(out)
}
/// What a stored model was built with.
pub fn kept(pins: &Pins) -> Vec<Library> {
    pins.iter().map(|(id, k)| Library { id: id.clone(), version: k.version.clone(), source: k.source.clone() }).collect()
}

impl Shelf {
    /// What to store with a model that called these entries.
    pub fn pins(&self, used: &BTreeMap<String, BTreeSet<String>>) -> Pins {
        let none = BTreeSet::new();
        let copy = |l: &Library| {
            let f = &self.facts[&l.id];
            Pin { version: l.version.clone(), license: f.license.clone(), digest: f.digest.clone(), source: library::trim(&l.source, used.get(&l.id).unwrap_or(&none)) }
        };
        self.books.iter().map(|l| (l.id.clone(), copy(l))).collect()
    }
    pub fn notices(&self) -> Vec<String> {
        let line = |(id, f): (&String, &Book)| {
            let new = f.newer.as_ref()?;
            let old = &self.books.iter().find(|b| b.id == *id)?.version;
            Some(format!("{id} {new} is available. This model keeps {old}. Build with update: [\"{id}\"] to move to it."))
        };
        self.facts.iter().filter_map(line).collect()
    }
    /// A copy that a model kept has only what it used then.
    pub fn explain(&self, e: anyhow::Error) -> anyhow::Error {
        let Some(Fault(v)) = e.downcast_ref::<Fault>() else { return e };
        if v["code"] != "unknown_entry" {
            return e;
        }
        let text = v["message"].as_str().unwrap_or_default();
        let Some((id, f)) = self.facts.iter().find(|(id, f)| f.part && text.starts_with(&format!("The library {id} "))) else { return e };
        let mut v = v.clone();
        v["message"] = json!(format!("{text} This model keeps only the entries it used, and that version of {id} is no longer installed."));
        v["fix"] = json!(match &f.newer {
            Some(new) => format!("Build with update: [\"{id}\"] to move to {new}."),
            None => format!("Install {id} again with kit.apply."),
        });
        Fault(v).into()
    }
}

/// Read a library once per text. Every project edit checks the kits.
pub fn catalog(l: &Library, shelf: &[Library]) -> Result<Catalog> {
    static READ: OnceLock<Mutex<BTreeMap<String, Catalog>>> = OnceLock::new();
    let key = world::fingerprint(&(&l.source, shelf.iter().map(|s| &s.source).collect::<Vec<_>>()));
    let lock = || READ.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = lock().get(&key) {
        return Ok(c.clone());
    }
    let made = library::catalog(&l.source, shelf).map_err(explain)?;
    let mut all = lock();
    if all.len() >= 64 {
        all.clear();
    }
    all.insert(key, made.clone());
    Ok(made)
}
/// The libraries that this one uses itself.
pub fn under(p: &Project, l: &Library) -> Result<Vec<Library>> {
    Ok(gather(p, &l.source, &Pins::new(), &Update::Named(vec![]))?.books.into_iter().filter(|b| b.id != l.id).collect())
}

/// A library file as a kit.
pub fn read(root: &Path, p: &Project, path: &str) -> Result<Value> {
    let file = engine::project::local(root, path)?;
    let size = std::fs::metadata(&file).with_context(|| format!("no library file at {path}"))?.len();
    ensure!(size <= 128 * 1024, "a parts library is at most 128 KiB");
    package(p, &std::fs::read_to_string(file)?)
}
/// Wrap a library file into the kit that carries it. Its first call says what
/// it is, so nobody writes a manifest by hand.
pub fn package(p: &Project, source: &str) -> Result<Value> {
    let own = Library { source: source.into(), ..Library::default() };
    let header = catalog(&own, &under(p, &own)?)?.header;
    let needs: Vec<String> = library::uses(source)
        .into_iter()
        .map(|(spec, _)| spec)
        .filter(|s| p.kits.contains_key(s.split('@').next().unwrap_or_default()))
        .map(|s| if s.contains('@') { s } else { format!("{s}@{}", order(p.kits[&s].opt("version").unwrap_or_default())[0]) })
        .collect();
    Ok(json!({"id":header.id,"version":header.version,"engineApi":world::ENGINE_API,"license":header.license,"author":header.author,
        "description":header.about,"targets":["headless","web"],"permissions":[],"requires":needs,FIELD:{"source":source}}))
}
/// Part of every check of a kit.
pub fn verify(p: &Project, kit: &Value) -> Result<()> {
    let Some(models) = kit.get(FIELD) else { return Ok(()) };
    let id = kit.text("id")?;
    let source = models["source"].as_str().filter(|_| models.as_object().is_some_and(|m| m.len() == 1));
    let Some(source) = source else {
        return Err(explain(crate::kernel::Fault::new("bad_kit", format!("`{FIELD}` in kit {id} holds the text of a parts library.")).fix(format!("{FIELD}: {{\"source\": \"library(...)\"}}"))));
    };
    let own = Library { id: id.into(), version: kit.text("version")?.into(), source: source.into() };
    let header = catalog(&own, &under(p, &own)?)?.header;
    ensure!(
        header.id == id && header.version == own.version && header.license == kit.text("license")?,
        "the library in kit {id} calls itself {} {} ({}). Its id, version and license must match the kit's",
        header.id,
        header.version,
        header.license
    );
    Ok(())
}
/// Build every entry once, so that a library with a broken part never gets in.
pub fn trial(p: &Project, kit: &Value) -> Result<Vec<String>> {
    let own = Library { id: kit.text("id")?.into(), version: kit.text("version")?.into(), source: kit[FIELD]["source"].as_str().unwrap_or_default().into() };
    let shelf = under(p, &own)?;
    let found = catalog(&own, &shelf)?;
    for name in found.entries.keys() {
        library::sample(&own, &shelf, name, &Default::default())
            .and_then(|doc| crate::kernel::eval::evaluate(&doc, &mut Default::default()))
            .map_err(|mut f| {
                f.message = format!("The entry {name} does not build with its defaults. {}", f.message);
                explain(f)
            })?;
    }
    Ok(found.entries.into_keys().collect())
}
pub fn find<'a>(there: &'a BTreeMap<String, (Library, String)>, id: &str) -> Result<&'a Library> {
    let known: Vec<&str> = there.keys().map(String::as_str).collect();
    there.get(id).map(|l| &l.0).ok_or_else(|| explain(unknown("library", id, &known)))
}
