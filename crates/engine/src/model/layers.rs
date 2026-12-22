//! Texture layer pooling, shared by export and the budget report in `build.plan`.
use super::bundle::exported;
use super::*;
use std::path::Path;
use world::{Asset, Project};

const MODELS: usize = 32;
const SHARED: usize = 32;
const LEVELS: usize = 32;
const NAMES: usize = 8;

/// One slot per distinct layer. Authored surfaces hold theirs, and identical
/// model layers share the first free one. Counting goes on past the limit.
pub(super) struct Pool {
    used: BTreeSet<u32>,
    surfaces: usize,
    slots: BTreeMap<String, Option<u32>>,
}
pub(super) struct Placed {
    /// None when every slot was already taken.
    pub slot: Option<u32>,
    pub first: bool,
}
impl Pool {
    pub(super) fn new(p: &Project) -> Result<Self> {
        let mut used = BTreeSet::new();
        for a in p.assets.values().filter(|a| a.format == "surface") {
            used.insert(a.settings.int("slot", 255)?);
        }
        Ok(Self { surfaces: used.len(), used, slots: BTreeMap::new() })
    }
    pub(super) fn place(&mut self, digest: &str) -> Placed {
        if let Some(&slot) = self.slots.get(digest) {
            return Placed { slot, first: false };
        }
        let slot = (0..MAX_TEXTURES as u32).find(|i| !self.used.contains(i));
        self.used.extend(slot);
        self.slots.insert(digest.to_owned(), slot);
        Placed { slot, first: true }
    }
    fn unique(&self) -> usize {
        self.surfaces + self.slots.len()
    }
}

#[test]
fn pool_keeps_high_slots_and_counts_overflow_only_once() {
    let mut pool = Pool {
        used: BTreeSet::from([0, 127]),
        surfaces: 2,
        slots: BTreeMap::new(),
    };
    for slot in (1..MAX_TEXTURES as u32).filter(|&n| n != 127) {
        let digest = slot.to_string();
        let placed = pool.place(&digest);
        assert!(placed.first);
        assert_eq!(placed.slot, Some(slot));
        let shared = pool.place(&digest);
        assert!(!shared.first);
        assert_eq!(shared.slot, Some(slot));
    }
    assert_eq!(pool.unique(), MAX_TEXTURES);
    assert_eq!(pool.place("extra").slot, None);
    assert!(!pool.place("extra").first);
    assert_eq!(pool.unique(), MAX_TEXTURES + 1);
}

#[derive(Default)]
struct Shared<'a> {
    /// The layer ID that export writes to `scenery.json`.
    id: String,
    copies: usize,
    models: BTreeSet<&'a str>,
}
struct Row<'a> {
    asset: &'a str,
    layers: usize,
    /// Distinct layers no other model has. Removing the model frees these.
    only: usize,
}
struct Usage {
    stored: usize,
    unique: usize,
    report: Value,
    top: String,
}
type Digests = BTreeMap<String, Vec<String>>;

fn digests(root: &Path, name: &str, a: &Asset) -> Result<Vec<String>> {
    let data = Package::for_asset(a, &crate::assets::bytes(root, a)?)
        .with_context(|| format!("Visual asset {name:?} could not be prepared"))?;
    Ok(data.maps.iter().map(|raw| world::digest(raw)).collect())
}
fn measure(root: &Path, p: &Project, cache: &mut Digests) -> Result<Usage> {
    for (name, a) in exported(p) {
        if !cache.contains_key(name) {
            cache.insert(name.clone(), digests(root, name, a)?);
        }
    }
    let mut pool = Pool::new(p)?;
    let mut layers = BTreeMap::<&str, Shared>::new();
    let mut stored = pool.surfaces;
    for (name, _) in exported(p) {
        for (i, key) in cache[name].iter().enumerate() {
            let first = pool.place(key).first;
            let row = layers.entry(key).or_default();
            if first {
                row.id = format!("{name}/{i}");
            }
            row.copies += 1;
            row.models.insert(name);
            stored += 1;
        }
    }
    let mut rows = exported(p)
        .map(|(name, _)| {
            let keys = cache[name].iter().map(String::as_str).collect::<BTreeSet<_>>();
            let only = keys.iter().filter(|k| layers[*k].models.len() == 1).count();
            Row { asset: name, layers: cache[name].len(), only }
        })
        .filter(|r| r.layers > 0)
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| (b.only, b.layers).cmp(&(a.only, a.layers)).then(a.asset.cmp(b.asset)));
    let mut shared = layers.into_values().filter(|l| l.copies > 1).collect::<Vec<_>>();
    shared.sort_by(|a, b| b.copies.cmp(&a.copies).then(a.id.cmp(&b.id)));

    let unique = pool.unique();
    let surfaces = p.assets.iter().filter(|(_, a)| a.format == "surface").map(|(k, _)| k);
    let mut report = json!({
        "limit": MAX_TEXTURES, "stored": stored, "unique": unique,
        "free": MAX_TEXTURES.saturating_sub(unique), "over": unique.saturating_sub(MAX_TEXTURES),
        "surfaces": {"layers": pool.surfaces, "assets": surfaces.take(MODELS).collect::<Vec<_>>()},
        "models": rows.iter().take(MODELS).map(|r| json!({
            "asset": r.asset, "layers": r.layers, "onlyHere": r.only,
        })).collect::<Vec<_>>(),
        "shared": shared.iter().take(SHARED).map(|l| json!({
            "layer": l.id, "copies": l.copies, "modelCount": l.models.len(),
            "models": l.models.iter().take(NAMES).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    if rows.len() > MODELS {
        report["omittedModels"] = json!({"count": rows.len() - MODELS,
            "layers": rows[MODELS..].iter().map(|r| r.layers).sum::<usize>()});
    }
    if shared.len() > SHARED {
        report["omittedShared"] = json!(shared.len() - SHARED);
    }
    let top = rows
        .iter()
        .take(5)
        .map(|r| format!("{} ({} layers, {} in no other model)", r.asset, r.layers, r.only))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Usage { stored, unique, report, top })
}

/// Why export has no slot left. `p` is the project or level being cooked.
pub(super) fn overflow(root: &Path, p: &Project) -> Result<String> {
    let u = measure(root, p, &mut Digests::new())?;
    Ok(format!(
        "project exceeds {MAX_TEXTURES} unique texture layers: {} after pooling {} identical copies ({} over). Largest contributors: {}. Combine small maps into one atlas or reuse maps between models. Run build.plan with usage:true to list the contributors and shared layers.",
        u.unique, u.stored - u.unique, u.unique - MAX_TEXTURES, u.top
    ))
}

/// Unique layers count per level, because each level is cooked with its own
/// slots. The fullest level is reported in detail.
pub fn texture_usage(root: &Path, p: &Project) -> Result<Value> {
    let mut cache = Digests::new();
    let mut levels = Vec::new();
    crate::levels::each_scope(p, |level, scene| {
        levels.push((level.map(str::to_owned), measure(root, scene, &mut cache)?));
        Ok(())
    })?;
    levels.sort_by(|(a, x), (b, y)| (y.unique, y.stored).cmp(&(x.unique, x.stored)).then(a.cmp(b)));
    let (level, fullest) = levels.first().context("no level to report")?;
    let mut out = fullest.report.clone();
    if level.is_some() {
        out["level"] = json!(level);
        out["levels"] = levels.iter().take(LEVELS).map(|(level, u)| json!({
            "level": level, "stored": u.stored, "unique": u.unique,
        })).collect();
        out["levelCount"] = json!(levels.len());
    }
    Ok(out)
}
