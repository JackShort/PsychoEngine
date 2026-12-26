//! Warm multi-tier hot-reloading preview session with full capture parity
//! (still / multi-view, clips with offline audio, and `render.sweep`).
use super::{
    ProgressTracker,
    audio_mix,
    history::{self, Way},
    image_io::{compose_grid, compose_sweep_sheet, encode_png, encode_thumbnail},
    interface_host::{InterfaceHost, Stage},
};
use crate::{
    audio::mixer::Library,
    bundle::{Bundle, Res, page_file},
    runtime::{StreamedCellFeed, parse},
};
use render::{Game, Image8, Packet, PlanarRenderer, Renderer};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

/// Bounded compressed virtual material page cache floor (256 MiB, scaling up
/// when `game.budgets.rendering.virtualCacheMiB` specifies a larger pool).
const VIRTUAL_PAGE_CACHE_LIMIT: usize = 256 * 1024 * 1024;

/// Maximum virtual tile settle draws for a view when feedback is active.
const VIRTUAL_SETTLE_LIMIT: u32 = 1024;

/// Most draws that load mesh pages for a view.
const PAGE_SETTLE_LIMIT: u32 = 2048;

/// Longest wait for the cells of a streamed world in one view.
pub(super) const CELL_SETTLE_LIMIT: Duration = Duration::from_secs(60);

/// Draws without a new page or another error scale after which a view has what
/// it can get. The renderer keeps a page for 8 frames after its last use and
/// learns what a frame needed up to 3 frames later.
const PAGE_SETTLE_CALM: u32 = 16;

/// Consecutive calm draws (no missing tiles, no staged tiles, no new page requests)
/// matching `tests/runtime/harness.mjs`.
const VIRTUAL_SETTLE_CALM: u32 = 6;
/// Frames without another level of detail before a still is taken. The slowest
/// shadow map follows within them.
pub(super) const DETAIL_SETTLE_CALM: u32 = 8;
/// Most frames that a still waits for that.
pub(super) const DETAIL_SETTLE_LIMIT: u32 = 120;
/// Warmup frames from which on a still also waits for its bounce light.
pub(super) const LIGHT_SETTLE_WARMUP: u32 = 8;
/// Most frames that this takes. They draw no picture.
pub(super) const LIGHT_SETTLE_LIMIT: u32 = 120;

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// Loaded GPU resource fingerprints driving cheapest-tier hot reload dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprints {
    pub profile: String,
    pub renderer: String,
    pub gpu_graph: String,
    /// `game.budgets`, which a renderer reads only when it opens.
    pub budgets: String,
    pub fixed_scenery: String,
    pub visuals: String,
    pub materials: String,
    pub sky: String,
    pub world: String,
    pub orders: String,
    pub width: u32,
    pub height: u32,
}

/// The cheapest hot-reload tier needed to transition from `prev` to `next`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadTier {
    /// Keep warm `Renderer` and `Game` untouched; seek/draw immediately.
    None,
    /// Only `world.json` (lighting/env/camera/state) or `orders.psbc` changed.
    Game,
    /// Only materials changed (`replace_materials_now`, preserving unchanged GPU textures).
    Materials,
    /// Only visual models changed (`replace_models_now`, preserving static scenery).
    Models,
    /// Static scenery, entities, terrain, or sky changed (`replace_scene_now`, preserving `Device` & compiled WGSL `Programs`).
    Scene,
    /// Custom `game.gpu` graph, `game.budgets`, `standard <-> compact` profile, or `spatial <-> planar` renderer changed.
    Full,
}

impl ReloadTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Game => "game",
            Self::Materials => "materials",
            Self::Models => "models",
            Self::Scene => "scene",
            Self::Full => "full",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReloadPlan {
    pub tier: ReloadTier,
    /// Whether `renderer.resize(w, h, ...)` must also be invoked (orthogonal to tiers 1-5).
    pub resize: bool,
}

/// Classify the cheapest hot-reload tier + orthogonal resize between two fingerprint sets.
pub fn classify_reload(prev: Option<&Fingerprints>, next: &Fingerprints) -> ReloadPlan {
    let Some(prev) = prev else {
        return ReloadPlan {
            tier: ReloadTier::Full,
            resize: false,
        };
    };
    if prev.profile != next.profile
        || prev.renderer != next.renderer
        || prev.gpu_graph != next.gpu_graph
        || prev.budgets != next.budgets
    {
        return ReloadPlan {
            tier: ReloadTier::Full,
            resize: false,
        };
    }
    let resize = prev.width != next.width || prev.height != next.height;
    let tier = if prev.fixed_scenery != next.fixed_scenery
        || prev.sky != next.sky
        || (prev.visuals != next.visuals && prev.materials != next.materials)
    {
        ReloadTier::Scene
    } else if prev.visuals != next.visuals {
        ReloadTier::Models
    } else if prev.materials != next.materials {
        ReloadTier::Materials
    } else if prev.world != next.world || prev.orders != next.orders {
        ReloadTier::Game
    } else {
        ReloadTier::None
    };
    ReloadPlan { tier, resize }
}

/// Extract optional `delayPages` detail page IDs to withhold from scene upload.
fn extract_delay_pages(req: &Value) -> HashSet<u32> {
    req.get("args")
        .and_then(|a| a.get("delayPages"))
        .or_else(|| req.get("delayPages"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64().and_then(|id| u32::try_from(id).ok()))
        .collect()
}

/// Checked view of a sealed build directory (`app-<build>/` web export or direct
/// content bundle) plus optional verified `candidate` overrides for `world.json`
/// and `orders.psbc`.
pub(super) struct BuildStore {
    pub(super) bundle: Bundle,
    candidate: BTreeMap<String, Vec<u8>>,
}

impl BuildStore {
    fn open(req: &Value) -> Res<Self> {
        let dir = PathBuf::from(req["dir"].as_str().ok_or("Missing build dir")?);
        let build = req["build"].as_str().unwrap_or_default().to_string();
        let seal = req["seal"].as_str().unwrap_or_default();

        let top_manifest_path = dir.join("manifest.json");
        let manifest_bytes = fs::read(&top_manifest_path)
            .map_err(|e| format!("Could not read manifest.json: {e}"))?;
        let computed_seal = sha256_hex(&manifest_bytes);
        if !seal.is_empty() && computed_seal != seal {
            return Err("Manifest changed during preview".into());
        }
        let manifest_val: Value = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| format!("Invalid manifest.json: {e}"))?;
        let build = if build.is_empty() {
            manifest_val["build"]
                .as_str()
                .ok_or("Missing build ID in manifest")?
                .to_string()
        } else {
            build
        };

        // Check if this is a web export (`app-<build>/`) or a direct content folder.
        let app_dir = dir.join(format!("app-{build}"));
        let content_dir = if app_dir.join("manifest.json").is_file() {
            // Verify every web export entry path is pinned under `app-<build>/`,
            // matching `tools/preview.mjs` line 52.
            if let Some(files) = manifest_val["files"].as_object() {
                let prefix = format!("app-{build}/");
                for (name, entry) in files {
                    if let Some(p) = entry["path"].as_str()
                        && (p != format!("{prefix}{name}") || name.contains(".."))
                    {
                        return Err(format!("Invalid file {name}"));
                    }
                }
            }
            app_dir
        } else {
            dir.clone()
        };

        let bundle = Bundle::open(&content_dir)?;

        // Verify optional candidate overrides (`orders.psbc` and `world.json` inside `req["work"]`).
        let mut candidate = BTreeMap::new();
        if let Some(cand) = req.get("candidate").filter(|v| v.is_object()) {
            let expected_parent = if seal.is_empty() {
                computed_seal.as_str()
            } else {
                seal
            };
            if cand["parent"].as_str() != Some(expected_parent) {
                return Err("Candidate belongs to a different build".into());
            }
            let work = PathBuf::from(req["work"].as_str().ok_or("Missing work dir")?);
            for (name, field) in [("orders.psbc", "code"), ("world.json", "world")] {
                let expected = cand[field]
                    .as_str()
                    .ok_or_else(|| format!("Missing candidate digest for {name}"))?;
                let data = fs::read(work.join(name))
                    .map_err(|e| format!("Could not read candidate {name}: {e}"))?;
                if sha256_hex(&data) != expected {
                    return Err(format!("Changed candidate {name}"));
                }
                candidate.insert(name.to_string(), data);
            }
        }

        Ok(Self {
            bundle,
            candidate,
        })
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.bundle.has(name)
    }

    pub(super) fn read(&self, name: &str) -> Res<Vec<u8>> {
        if !self.bundle.has(name) {
            return Err(format!("Invalid file {name}"));
        }
        if let Some(override_bytes) = self.candidate.get(name) {
            // Still verify the underlying sealed file exists & matches manifest pin.
            let _ = self.bundle.read(name)?;
            return Ok(override_bytes.clone());
        }
        self.bundle.read(name)
    }

    pub(super) fn text(&self, name: &str) -> Res<String> {
        String::from_utf8(self.read(name)?).map_err(|_| format!("Invalid UTF-8 text: {name}"))
    }

    fn sha256(&self, name: &str) -> Option<String> {
        if let Some(bytes) = self.candidate.get(name) {
            return Some(sha256_hex(bytes));
        }
        self.bundle.sha256(name).map(String::from)
    }

    fn library(&self) -> Library {
        Library::new(&self.bundle)
    }
}

/// Split the foundation into `(fixed_prefix, visual_suffix)` using the
/// ART1 header (`[0x41525431, id, verts, indices, clusters]`, Vertex=32B, Cluster=48B).
fn split_foundation_sections(base: &[u8]) -> (&[u8], &[u8]) {
    if base.len() < 20 {
        return (base, &[]);
    }
    let u32_at = |off: usize| u32::from_le_bytes(base[off..off + 4].try_into().unwrap());
    if u32_at(0) != 0x4152_5431 {
        return (base, &[]);
    }
    let verts = u32_at(8) as usize;
    let indices = u32_at(12) as usize;
    let clusters = u32_at(16) as usize;
    let fixed_len = 20usize
        .saturating_add(verts.saturating_mul(32))
        .saturating_add(indices.saturating_mul(4))
        .saturating_add(clusters.saturating_mul(48));
    if fixed_len <= base.len() {
        (&base[..fixed_len], &base[fixed_len..])
    } else {
        (base, &[])
    }
}

/// Strip dynamic lighting/weather/scripts/state/camera-only edits AND asset
/// catalog entries (which are tracked independently by `materials`, `visuals`,
/// `sky`, and `fixed_scenery`) from `world.json`, while preserving structural
/// scene state baked into GPU `Persistent` (`lamps`, `decals`, `medium`,
/// `effects`, `bends`, `rtt`, `terrain`, static entity transforms).
fn strip_dynamic_world(world: &Value) -> Value {
    let mut copy = world.clone();
    if let Some(root) = copy.as_object_mut() {
        root.remove("scripts");
        root.remove("assets");
        root.remove("ui");
        root.remove("materials");
        root.remove("materialInstances");
        root.remove("materialFunctions");
    }
    if let Some(game) = copy.get_mut("game").and_then(Value::as_object_mut) {
        game.remove("seed");
        game.remove("gpu");
        if let Some(env) = game.get_mut("environment").and_then(Value::as_object_mut) {
            for k in [
                "sun",
                "sunStrength",
                "clouds",
                "rain",
                "fog",
                "wind",
                "exposure",
                "dayCycle",
                "sky",
            ] {
                env.remove(k);
            }
        }
        if let Some(terrain) = game.get_mut("terrain").and_then(Value::as_object_mut) {
            // Surface material bindings are tracked by the `materials` fingerprint.
            terrain.remove("surfaces");
        }
        if let Some(play) = game.get_mut("play").and_then(Value::as_object_mut) {
            play.remove("state");
            play.remove("audio");
        }
    }
    if let Some(entities) = copy
        .get_mut("scene")
        .and_then(|s| s.get_mut("entities"))
        .and_then(Value::as_array_mut)
    {
        entities.retain(|e| {
            let Some(comps) = e["components"].as_object() else {
                return true;
            };
            // Pure camera-only entities only affect view selection, not GPU scenery.
            !(comps.contains_key("Camera")
                && comps
                    .keys()
                    .all(|k| matches!(k.as_str(), "Camera" | "Transform")))
        });
    }
    copy
}

/// SHA-256 digest of `world.json`'s authored material definitions
/// (`materials`, `materialInstances`, `materialFunctions`).
fn world_materials_sha(world_val: &Value) -> String {
    sha256_hex(
        json!({
            "materials": world_val["materials"],
            "materialInstances": world_val["materialInstances"],
            "materialFunctions": world_val["materialFunctions"],
        })
        .to_string()
        .as_bytes(),
    )
}

/// SHA-256 digest of the cooked `.mat` texture set (`scenery.json`'s `materials`
/// manifest plus all `materials/*` file digests in the sealed bundle).
fn cooked_materials_fingerprint(store: &BuildStore, scenery_val: &Value) -> String {
    let mat_files: BTreeMap<&str, Option<String>> = store
        .bundle
        .files()
        .keys()
        .filter(|k| k.starts_with("materials/") || k.contains("/materials/"))
        .map(|k| (k.as_str(), store.sha256(k)))
        .collect();
    sha256_hex(
        json!({
            "manifest": scenery_val["materials"],
            "files": mat_files,
        })
        .to_string()
        .as_bytes(),
    )
}

/// Parse optional `req["fingerprints"]` (accepting both snake_case and camelCase)
/// or derive identical SHA-256 fingerprints directly from the sealed bundle.
#[allow(clippy::too_many_arguments)]
fn resolve_fingerprints(
    req: &Value,
    store: &BuildStore,
    world_bytes: &[u8],
    orders_bytes: &[u8],
    world_val: &Value,
    scenery_val: &Value,
    foundation_bytes: &[u8],
    compact: bool,
    width: u32,
    height: u32,
) -> Fingerprints {
    let profile = if compact { "compact" } else { "standard" }.to_string();
    let renderer = store
        .bundle
        .manifest
        .get("renderer")
        .and_then(Value::as_str)
        .unwrap_or("spatial")
        .to_string();
    let world_sha = sha256_hex(world_bytes);
    let orders_sha = sha256_hex(orders_bytes);

    let derived = derive_fingerprints(
        store,
        &profile,
        &renderer,
        &world_sha,
        &orders_sha,
        world_val,
        scenery_val,
        foundation_bytes,
        width,
        height,
    );

    let Some(supplied) = req.get("fingerprints").and_then(Value::as_object) else {
        return derived;
    };
    let pick = |snake: &str, camel: &str, fallback: String| -> String {
        supplied
            .get(snake)
            .or_else(|| supplied.get(camel))
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or(fallback)
    };
    // Combine supplied `fixedScenery` (which covers mesh cook inputs) with the
    // structural world hash (which covers GPU-resident authored lights, decals,
    // fog volumes, and effects that do not trigger a mesh recook in stage.rs).
    let world_struct_sha = sha256_hex(strip_dynamic_world(world_val).to_string().as_bytes());
    let supplied_fixed = supplied
        .get("fixed_scenery")
        .or_else(|| supplied.get("fixedScenery"))
        .and_then(Value::as_str);
    let fixed_scenery = match supplied_fixed {
        Some(s) => sha256_hex(format!("{s}:{world_struct_sha}").as_bytes()),
        None => derived.fixed_scenery,
    };
    // Combine supplied `materials` (which covers the base stage's surface cook
    // inputs) with `world.json`'s authored materials/instances/functions so
    // candidate `world.json` overrides (e.g. `materialInstances` / `materialParams`
    // sweeps) still classify as `ReloadTier::Materials` instead of `ReloadTier::Game`
    // or `ReloadTier::Scene`.
    let world_materials = world_materials_sha(world_val);
    let supplied_materials = supplied.get("materials").and_then(Value::as_str);
    let materials = match supplied_materials {
        Some(s) => sha256_hex(format!("{s}:{world_materials}").as_bytes()),
        None => derived.materials,
    };
    Fingerprints {
        profile: pick("profile", "profile", derived.profile),
        renderer: pick("renderer", "renderer", derived.renderer),
        gpu_graph: pick("gpu_graph", "gpuGraph", derived.gpu_graph),
        budgets: derived.budgets,
        fixed_scenery,
        visuals: pick("visuals", "visuals", derived.visuals),
        materials,
        sky: pick("sky", "sky", derived.sky),
        world: pick("world", "world", derived.world),
        orders: pick("orders", "orders", derived.orders),
        width,
        height,
    }
}

#[allow(clippy::too_many_arguments)]
fn derive_fingerprints(
    store: &BuildStore,
    profile: &str,
    renderer: &str,
    world_sha: &str,
    orders_sha: &str,
    world_val: &Value,
    scenery_val: &Value,
    foundation_bytes: &[u8],
    width: u32,
    height: u32,
) -> Fingerprints {
    let gpu_graph = sha256_hex(
        json!({
            "id": world_val["game"]["id"],
            "scene": world_val["game"]["scene"],
            "hasPlay": world_val["game"]["play"].is_object(),
            "gpu": world_val["game"]["gpu"],
            "pluginConfigs": world_val["game"]["pluginConfigs"],
            "planarInterface": if renderer == "planar" { store.sha256("interface.pui") } else { None },
        })
        .to_string()
        .as_bytes(),
    );

    let (fixed_mesh, visual_mesh) = split_foundation_sections(foundation_bytes);
    let static_pages: Vec<Value> = scenery_val["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_u64().is_some_and(|id| id > 0 && id < 32))
        .map(|p| {
            let name = p["name"].as_str().unwrap_or_default();
            json!({
                "page": p,
                "fileSha": store.sha256(&format!("scenery/{name}.mesh")),
            })
        })
        .collect();
    let visual_pages: Vec<Value> = scenery_val["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_u64().is_some_and(|id| id >= 32))
        .map(|p| {
            let name = p["name"].as_str().unwrap_or_default();
            json!({
                "page": p,
                "fileSha": store.sha256(&format!("scenery/{name}.mesh")),
            })
        })
        .collect();

    let fixed_scenery = sha256_hex(
        json!({
            "worldStructure": strip_dynamic_world(world_val),
            "foundationFixed": sha256_hex(fixed_mesh),
            "version": scenery_val["version"],
            "prototypes": scenery_val["prototypes"],
            "prototypeHierarchy": scenery_val["prototypeHierarchy"],
            "proxies": scenery_val["proxies"],
            "lights": scenery_val["lights"],
            "labels": scenery_val["labels"],
            "traced": scenery_val["traced"],
            "staticPages": static_pages,
            "levels": store.sha256("levels.json"),
            "nav": store.sha256(world::levels::stream::cooked::FILE),
        })
        .to_string()
        .as_bytes(),
    );

    let visuals = sha256_hex(
        json!({
            "visuals": scenery_val["visuals"],
            "foundationVisual": sha256_hex(visual_mesh),
            "visualPages": visual_pages,
        })
        .to_string()
        .as_bytes(),
    );

    let mat_files: BTreeMap<&str, Option<String>> = store
        .bundle
        .files()
        .keys()
        .filter(|k| k.starts_with("materials/") || k.contains("/materials/"))
        .map(|k| (k.as_str(), store.sha256(k)))
        .collect();
    let materials = sha256_hex(
        json!({
            "manifest": scenery_val["materials"],
            "files": mat_files,
            "materials": world_val["materials"],
            "materialInstances": world_val["materialInstances"],
            "materialFunctions": world_val["materialFunctions"],
        })
        .to_string()
        .as_bytes(),
    );

    let sky = sha256_hex(
        json!({
            "envSky": world_val["game"]["environment"]["sky"],
            "backgroundWidth": scenery_val["backgroundWidth"],
            "worldSky": store.sha256("world.sky"),
            "backgroundSky": store.sha256("background.sky"),
        })
        .to_string()
        .as_bytes(),
    );

    Fingerprints {
        profile: profile.to_string(),
        renderer: renderer.to_string(),
        gpu_graph,
        budgets: sha256_hex(world_val["game"]["budgets"].to_string().as_bytes()),
        fixed_scenery,
        visuals,
        materials,
        sky,
        world: world_sha.to_string(),
        orders: orders_sha.to_string(),
        width,
        height,
    }
}

/// Bounded compressed LRU cache for virtual texture pages.
pub(super) struct VirtualPageCache {
    entries: VecDeque<(String, Vec<u8>)>,
    bytes: usize,
    limit: usize,
}

impl VirtualPageCache {
    fn new(limit: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    fn get(&mut self, key: &str) -> Option<Vec<u8>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, data) = self.entries.remove(pos)?;
        let copy = data.clone();
        self.entries.push_back((k, data));
        Some(copy)
    }

    fn insert(&mut self, key: String, data: Vec<u8>) {
        if self.limit == 0 || data.len() > self.limit {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key)
            && let Some((_, old)) = self.entries.remove(pos)
        {
            self.bytes = self.bytes.saturating_sub(old.len());
        }
        while self.bytes + data.len() > self.limit {
            let Some((_, old)) = self.entries.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(old.len());
        }
        self.bytes += data.len();
        self.entries.push_back((key, data));
    }
}

pub(super) enum HeadlessView {
    Spatial(Box<Renderer>),
    Planar(Box<PlanarRenderer>),
}

impl HeadlessView {
    pub(super) fn spatial_mut(&mut self) -> Option<&mut Renderer> {
        match self {
            Self::Spatial(r) => Some(r),
            Self::Planar(_) => None,
        }
    }
    pub(super) fn spatial(&self) -> Option<&Renderer> {
        match self {
            Self::Spatial(r) => Some(r),
            Self::Planar(_) => None,
        }
    }
    pub(super) fn report(&self) -> Value {
        match self {
            Self::Spatial(r) => parse(&r.report()),
            Self::Planar(r) => parse(&r.report()),
        }
    }
    fn frame_number(&self) -> u32 {
        match self {
            Self::Spatial(r) => r.frame_number(),
            Self::Planar(r) => r.frame_number(),
        }
    }
    fn take_capture(&mut self) -> Res<Option<Image8>> {
        match self {
            Self::Spatial(r) => r.take_capture(),
            Self::Planar(r) => r.take_capture(),
        }
    }
    fn stage(&mut self) -> &mut dyn Stage {
        match self {
            Self::Spatial(r) => &mut **r,
            Self::Planar(r) => &mut **r,
        }
    }
    fn resize(&mut self, w: u32, h: u32) {
        match self {
            Self::Spatial(r) => r.resize(w, h, 1.0, None, None),
            Self::Planar(r) => r.resize(w, h),
        }
    }
}

pub(super) struct Active {
    pub(super) view: HeadlessView,
    pub(super) game: Game,
    pub(super) opening: String,
    pub(super) world: Value,
    pub(super) orders: Vec<u8>,
    pub(super) nav_tiles: Vec<u8>,
    pub(super) scenery: Value,
    pub(super) store: BuildStore,
    pub(super) fingerprints: Fingerprints,
    pub(super) interface_sha: Option<String>,
    pub(super) loaded_pages: HashSet<u32>,
    pub(super) virtual_cache: VirtualPageCache,
    pub(super) levels_index: Option<Value>,
    pub(super) opening_level: Option<String>,
    pub(super) current_level: Option<String>,
    pub(super) level_prefix: String,
    pub(super) cells: Option<StreamedCellFeed>,
}

impl Active {
    /// The interface to draw for a request's `interface` option. A planar
    /// picture is drawn by its interface, so it always has one.
    fn interface(&self, options: Option<&Value>) -> Res<Option<InterfaceHost>> {
        let planar = self.view.spatial().is_none();
        let plain = json!({"mode": "composite"});
        let options = match options.filter(|v| v.is_object()) {
            Some(options) => options,
            None if planar => &plain,
            None => return Ok(None),
        };
        if planar && options["mode"] == "layer" {
            return Err("A planar project has no scene behind its interface. Use interface composite".into());
        }
        if !self.store.has("interface.pui") {
            return Err("This project has no interface to capture".into());
        }
        InterfaceHost::new(
            options,
            self.store.read("interface.pui")?,
            &self.game,
            &self.world,
            &self.store.bundle.manifest["presentation"],
            [self.fingerprints.width, self.fingerprints.height],
            &self.fingerprints.profile,
        )
        .map(Some)
    }
}

/// Persistent warm GPU session owned by the dedicated GPU worker thread.
pub struct PreviewSession {
    active: Option<Active>,
    terrain_erode: Option<super::terrain_erode::TerrainErodeContext>,
}

impl Default for PreviewSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewSession {
    pub fn new() -> Self {
        Self {
            active: None,
            terrain_erode: None,
        }
    }

    pub(super) fn active_mut(&mut self) -> Option<&mut Active> {
        self.active.as_mut()
    }

    fn handle_terrain_erode(
        &mut self,
        req: &Value,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<Value> {
        if self.terrain_erode.is_none() {
            self.terrain_erode = Some(super::terrain_erode::TerrainErodeContext::new_headless()?);
        }
        let ctx = self
            .terrain_erode
            .as_ref()
            .expect("terrain erode context initialized");
        ctx.handle_request(req, cancelled, progress)
    }

    pub fn handle_request(
        &mut self,
        req: &Value,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<Value> {
        if req["mode"].as_str() == Some("diagnose") {
            return super::diagnose::handle(self, req, cancelled, progress);
        }
        #[cfg(feature = "path-tracer")]
        if req["mode"].as_str() == Some("bake") {
            return super::bake::handle(self, req, cancelled, progress);
        }
        if req["mode"].as_str() == Some("terrain_erode") {
            return self.handle_terrain_erode(req, cancelled, progress);
        }
        let width = req["width"].as_u64().ok_or("Missing width")? as u32;
        let height = req["height"].as_u64().ok_or("Missing height")? as u32;
        let compact = req["compact"] == Value::Bool(true);
        let work = PathBuf::from(req["work"].as_str().ok_or("Missing work directory")?);
        let tick = req["tick"].as_u64().unwrap_or(0) as u32;
        let warmup = req["warmup"].as_u64().unwrap_or(16) as u32;
        let frames = req["frames"].as_u64().unwrap_or(1) as u32;
        let fps = req["fps"].as_u64().unwrap_or(24).max(1) as u32;
        let jitter = req.get("jitter").and_then(Value::as_bool).unwrap_or(true);
        let debug = req["debug"].as_u64().unwrap_or(0) as u32;
        let debug_draw = req["debugDraw"] == Value::Bool(true);

        let status = self.load_scene(req, compact, width, height, cancelled, progress)?;
        let active = self.active.as_mut().ok_or("Renderer not initialized")?;

        // Reset per-request presentation toggles so nothing leaks between captures.
        if let Some(r) = active.view.spatial_mut() {
            r.set_debug_draw(debug_draw);
            r.set_anti_aliasing("tsr");
            r.interface_close();
        }

        if let Some(series) = req.get("series").filter(|v| v.is_array()) {
            return run_sweep(
                active,
                req,
                series,
                status,
                &work,
                width,
                height,
                warmup,
                jitter,
                cancelled,
                progress,
            );
        }

        let recording = req.get("recording").filter(|v| v.is_object());
        let views = req["views"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("Missing views")?;

        let digest = pose(
            &mut active.game,
            &active.opening,
            recording,
            tick,
            cancelled,
            progress,
        )?;

        let mut interface = active.interface(req.get("interface"))?;
        if let Some(host) = &mut interface {
            host.advance(active.view.stage(), &mut active.game, tick, cancelled, progress)?;
            if active.game.digest() != digest {
                return Err("Replay for the interface reached another state".into());
            }
        }

        let total_draws = (views.len() as u64) * u64::from(frames);
        progress.step_phase("frames", Some(0), Some(total_draws));
        if frames > 1 {
            fs::create_dir_all(work.join("png"))
                .map_err(|e| format!("Failed to create png directory: {e}"))?;
        }

        let mut lenses: Vec<Value> = Vec::with_capacity(views.len());
        let mut first_images: Vec<Vec<u8>> = Vec::with_capacity(views.len());
        let mut virtual_tiles: Vec<Value> = Vec::new();
        let mut geometry_pages = Vec::new();
        let mut streamed_cells: Vec<Value> = Vec::new();
        let mut traces: Vec<Value> = Vec::new();
        let mut frames_kept: Vec<Value> = Vec::new();
        let trace = req.get("pathTrace").filter(|v| v.is_object());
        let mut notices = Vec::new();
        let mut done = 0u64;

        let mut way = None;
        for spec in views {
            for i in 0..frames {
                if cancelled.load(Ordering::Acquire) {
                    return Err("Capture cancelled".into());
                }
                let t = tick + ((f64::from(i) * 60.0 / f64::from(fps)).round() as u32);
                let first = i == 0;
                let draw_count = if first { warmup + 1 } else { 1 };
                let spatial = active.view.spatial().is_some();
                let lens = |game: &Game| resolve_lens(&active.world, game, spec, spatial);
                let shown = active.game.tick();
                history::along(&mut active.view, &mut active.game, &way, spec, &lens, t, |view, game, to| match &mut interface {
                    Some(host) => host.advance(view.stage(), game, to, cancelled, progress),
                    None => advance_to(game, to, "replay", t, cancelled, progress),
                })?;
                let cut = !first && follows_game(spec) && has_cut(&active.game, shown);
                let (image8, lens, settled) = draw_view(
                    active,
                    &mut way,
                    spec,
                    t,
                    draw_count,
                    first,
                    cut,
                    frames > 1,
                    jitter,
                    debug,
                    trace.map(|options| Trace { options, done, of: total_draws, keep: (&work, done) }),
                    cancelled,
                    progress,
                )?;
                traces.extend(settled.trace);
                let layers = req["layers"].as_array().filter(|_| first);
                if layers.is_some() || trace.is_some_and(|t| t["passes"].is_array()) {
                    let r = active.view.spatial().ok_or("passes need a scene with a perspective camera")?;
                    let frame = parse(&r.report());
                    if let Some(names) = layers {
                        let names: Vec<&str> = names.iter().filter_map(Value::as_str).filter(|n| *n != "sight").collect();
                        let shown = r.diagnostic_frame_now(&active.game, &json!({"passes": names}).to_string())?;
                        for (name, bytes) in &shown.buffers {
                            keep_layer(&work, done, name, bytes)?;
                        }
                    }
                    frames_kept.push(layer_frame(&frame));
                }
                if first
                    && let Some(host) = interface.as_ref().filter(|host| host.apart)
                    && let Some(r) = active.view.spatial_mut()
                {
                    let path = work.join(format!("interface-{}.rgba", lenses.len()));
                    fs::write(&path, host.pixels(r, &active.game)?)
                        .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
                }
                if first {
                    first_images.push(image8.rgba.clone());
                    lenses.push(lens);
                    virtual_tiles.extend(settled.tiles);
                    geometry_pages.extend(settled.pages);
                    streamed_cells.extend(settled.cells);
                    crate::notices::gather(&mut notices, &active.view.report());
                } else if let Some(cells) = settled.cells && cells["settled"] == false {
                    streamed_cells.pop();
                    streamed_cells.push(cells);
                }
                if frames > 1 {
                    let png_bytes = encode_png(image8.width, image8.height, &image8.rgba)?;
                    let path = work.join("png").join(format!("{i:06}.png"));
                    fs::write(&path, &png_bytes)
                        .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
                }
                done += 1;
                progress.step_phase("frames", Some(done), Some(total_draws));
            }
        }

        let mut audio_report = None;
        if frames > 1 && req["audio"] == Value::Bool(true) {
            let audio_samples = req["audioSamples"].as_u64().unwrap_or(0);
            let library = active.store.library();
            let world_snapshot = active.world.clone();
            let presentation = active.store.bundle.manifest["presentation"].clone();
            let opening_snapshot = active.opening.clone();
            let (wav_bytes, report) = audio_mix::render_clip_audio(
                &mut active.game,
                &opening_snapshot,
                recording,
                &world_snapshot,
                &presentation,
                library,
                &views[0],
                tick,
                audio_samples,
                cancelled,
                progress,
                |g, open, rec, target| replay_to(g, open, rec, target, cancelled, progress),
                |g, spec| {
                    let mut lens = resolve_lens(&world_snapshot, g, spec, true)?;
                    if follows_game(spec) {
                        lens["cut"] = json!(parse(&g.game_camera(1.0))["cut"] == true);
                    }
                    Ok(lens)
                },
            )?;
            let wav_path = work.join("mix.wav");
            fs::write(&wav_path, &wav_bytes)
                .map_err(|e| format!("Failed to write {}: {e}", wav_path.display()))?;
            audio_report = Some(report);
        }

        // Composite image.png (single view or ceil(sqrt(N)) grid) and thumb.jpg (<= 768x512).
        let (sheet_w, sheet_h, sheet_rgba) = if first_images.len() == 1 {
            (width, height, first_images.remove(0))
        } else {
            let refs: Vec<&[u8]> = first_images.iter().map(Vec::as_slice).collect();
            compose_grid(&refs, width, height)?
        };
        let sheet_png = encode_png(sheet_w, sheet_h, &sheet_rgba)?;
        fs::write(work.join("image.png"), &sheet_png)
            .map_err(|e| format!("Failed to write image.png: {e}"))?;
        let thumb_jpg = encode_thumbnail(sheet_w, sheet_h, &sheet_rgba, 768, 512, 82)?;
        fs::write(work.join("thumb.jpg"), &thumb_jpg)
            .map_err(|e| format!("Failed to write thumb.jpg: {e}"))?;

        let mut out = status;
        out["frames"] = json!(frames);
        out["fps"] = json!(fps);
        out["tick"] = json!(tick);
        out["digest"] = json!(digest);
        out["warmup"] = json!(warmup);
        out["lenses"] = Value::Array(lenses);
        out["resolution"] = json!([width, height]);
        if !virtual_tiles.is_empty() {
            out["virtualTiles"] = Value::Array(virtual_tiles);
        }
        if !geometry_pages.is_empty() {
            out["geometryPages"] = Value::Array(geometry_pages);
        }
        if !streamed_cells.is_empty() {
            out["streamedCells"] = Value::Array(streamed_cells);
        }
        if !traces.is_empty() {
            out["pathTrace"] = Value::Array(traces);
        }
        if !frames_kept.is_empty() {
            out["layers"] = Value::Array(frames_kept);
        }
        if !notices.is_empty() {
            out["notices"] = Value::Array(notices);
        }
        if let Some(report) = audio_report {
            out["audioReport"] = report;
        }
        Ok(out)
    }

    pub(super) fn load_scene(
        &mut self,
        req: &Value,
        compact: bool,
        width: u32,
        height: u32,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<Value> {
        progress.step_phase("load", None, None);
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let warm = self.active.is_some();
        let held = extract_delay_pages(req);
        let store = BuildStore::open(req)?;
        let planar = store.bundle.manifest["renderer"].as_str() == Some("planar");

        let world_bytes = store.read("world.json")?;
        let orders_bytes = store.read("orders.psbc")?;
        progress.step_tick();
        let world_text =
            String::from_utf8(world_bytes.clone()).map_err(|_| "Invalid UTF-8 world.json")?;
        let world_val: Value =
            serde_json::from_str(&world_text).map_err(|e| format!("Invalid world.json: {e}"))?;

        let (scenery_text, scenery_val, foundation_bytes) = if planar {
            (
                r#"{"materials":[],"pages":[]}"#.to_string(),
                json!({"materials":[],"pages":[]}),
                Vec::new(),
            )
        } else {
            let stext = store.text("scenery.json")?;
            let sval: Value = serde_json::from_str(&stext)
                .map_err(|e| format!("Invalid scenery.json: {e}"))?;
            let base = crate::bundle::foundation(&sval, "", |name| store.read(name))?;
            progress.step_tick();
            (stext, sval, base)
        };

        let next_fp = resolve_fingerprints(
            req,
            &store,
            &world_bytes,
            &orders_bytes,
            &world_val,
            &scenery_val,
            &foundation_bytes,
            compact,
            width,
            height,
        );
        let mut plan = classify_reload(self.active.as_ref().map(|a| &a.fingerprints), &next_fp);
        // A warm renderer cannot unload an already-resident detail page in place.
        // If `delayPages` withholds a page that is already loaded, reload the scene
        // fresh while keeping `wgpu::Device` & compiled WGSL `Programs` hot.
        if !planar
            && !held.is_empty()
            && matches!(
                plan.tier,
                ReloadTier::None | ReloadTier::Game | ReloadTier::Materials | ReloadTier::Models
            )
            && self
                .active
                .as_ref()
                .is_some_and(|a| held.iter().any(|id| a.loaded_pages.contains(id)))
        {
            plan.tier = ReloadTier::Scene;
        }
        // The later frames of a clip draw with the mesh pages that arrived by
        // then. In a scene larger than its pool these depend on the views
        // before, so a clip fills the pool afresh, as a new worker does.
        if req["frames"].as_u64().unwrap_or(1) > 1
            && matches!(plan.tier, ReloadTier::None | ReloadTier::Game)
            && self.active.as_ref().is_some_and(|a| a.levels_index.is_none() && more_pages(&a.scenery, &a.loaded_pages))
        {
            plan.tier = ReloadTier::Models;
        }

        // Apply orthogonal resize for warm tiers 1-5 before any hot reload.
        if plan.resize
            && let Some(active) = self.active.as_mut()
        {
            active.view.resize(width, height);
            active.fingerprints.width = width;
            active.fingerprints.height = height;
        }

        let mut materials_reply: Option<Value> = None;
        let effective_tier = match plan.tier {
            ReloadTier::None => {
                if let Some(active) = self.active.as_mut() {
                    let next_ui_sha = store.sha256("interface.pui");
                    if planar
                        && next_ui_sha != active.interface_sha
                        && store.has("interface.pui")
                        && let HeadlessView::Planar(r) = &mut active.view
                    {
                        let pack = store.read("interface.pui")?;
                        r.interface_load(&pack)?;
                        active.interface_sha = next_ui_sha;
                    }
                    active.store = store;
                    active.fingerprints = next_fp;
                    if !planar && let Some(r) = active.view.spatial_mut() {
                        upload_mesh_pages(
                            r,
                            &active.store,
                            &active.scenery,
                            &active.level_prefix,
                            &mut active.loaded_pages,
                            &held,
                            cancelled,
                            progress,
                        )?;
                    }
                }
                ReloadTier::None
            }
            ReloadTier::Game => {
                let active = self.active.as_mut().expect("warm active");
                let next_ui_sha = store.sha256("interface.pui");
                if planar
                    && next_ui_sha != active.interface_sha
                    && store.has("interface.pui")
                    && let HeadlessView::Planar(r) = &mut active.view
                {
                    let pack = store.read("interface.pui")?;
                    r.interface_load(&pack)?;
                    active.interface_sha = next_ui_sha;
                }
                let nav_tiles = read_nav_tiles(&store)?;
                let game = Game::with_navigation(&world_text, &orders_bytes, &nav_tiles)?;
                let opening = game.save();
                active.opening_level = parse(&game.level_status())["id"].as_str().map(String::from);
                active.current_level = active.opening_level.clone();
                active.level_prefix.clear();
                active.game = game;
                active.opening = opening;
                active.world = world_val;
                active.orders = orders_bytes;
                active.nav_tiles = nav_tiles;
                active.store = store;
                active.fingerprints = next_fp;
                if !planar && let Some(r) = active.view.spatial_mut() {
                    upload_mesh_pages(
                        r,
                        &active.store,
                        &active.scenery,
                        &active.level_prefix,
                        &mut active.loaded_pages,
                        &held,
                        cancelled,
                        progress,
                    )?;
                }
                ReloadTier::Game
            }
            ReloadTier::Materials if !planar => {
                // When only `world.json`'s `materials`/`materialInstances`/`materialFunctions`
                // changed (and cooked `.mat` files + `scenery["materials"]` are identical),
                // skip re-reading `coarse.mat`, keep resident GPU textures + `virtual_cache`
                // warm, and let `replace_materials_now` take the zero-texture-upload fast path.
                let textures_unchanged = {
                    let active = self.active.as_ref().expect("warm active");
                    active.level_prefix.is_empty()
                        && cooked_materials_fingerprint(&active.store, &active.scenery)
                            == cooked_materials_fingerprint(&store, &scenery_val)
                };
                let coarse = if textures_unchanged {
                    None
                } else {
                    read_optional(&store, "materials/coarse.mat")?
                };
                let active = self.active.as_mut().expect("warm active");
                if active.fingerprints.world != next_fp.world
                    || active.fingerprints.orders != next_fp.orders
                    || active.world != world_val
                {
                    let nav_tiles = read_nav_tiles(&store)?;
                    let game = Game::with_navigation(&world_text, &orders_bytes, &nav_tiles)?;
                    active.opening = game.save();
                    active.game = game;
                    active.world = world_val.clone();
                    active.orders = orders_bytes.clone();
                    active.nav_tiles = nav_tiles;
                }
                let swapped = active
                    .view
                    .spatial_mut()
                    .expect("spatial")
                    .replace_materials_now(
                        &active.game,
                        &scenery_text,
                        coarse.as_deref().unwrap_or(&[]),
                    );
                match swapped {
                    Ok(reply_text) => {
                        materials_reply = Some(parse(&reply_text));
                        active.scenery = scenery_val;
                        active.store = store;
                        if !textures_unchanged {
                            active.virtual_cache.clear();
                            let r = active.view.spatial_mut().expect("spatial");
                            upload_fine_materials(
                                r,
                                &active.store,
                                &active.scenery,
                                &active.level_prefix,
                                compact,
                                cancelled,
                                progress,
                            )?;
                        }
                        active.fingerprints = next_fp;
                        ReloadTier::Materials
                    }
                    Err(_) => {
                        // Safe fallback to Scene (or Full) if material replacement cannot run in place.
                        self.reload_scene_or_full(
                            store,
                            &world_text,
                            world_val,
                            orders_bytes,
                            &scenery_text,
                            scenery_val,
                            foundation_bytes,
                            compact,
                            width,
                            height,
                            next_fp,
                            &held,
                            cancelled,
                            progress,
                        )?
                    }
                }
            }
            ReloadTier::Models if !planar => {
                let active = self.active.as_mut().expect("warm active");
                if active.fingerprints.world != next_fp.world
                    || active.fingerprints.orders != next_fp.orders
                {
                    let nav_tiles = read_nav_tiles(&store)?;
                    let game = Game::with_navigation(&world_text, &orders_bytes, &nav_tiles)?;
                    active.opening = game.save();
                    active.game = game;
                    active.world = world_val.clone();
                    active.orders = orders_bytes.clone();
                    active.nav_tiles = nav_tiles;
                }
                let swapped = active
                    .view
                    .spatial_mut()
                    .expect("spatial")
                    .replace_models_now(&active.game, &scenery_text, &foundation_bytes);
                match swapped {
                    Ok(_) => {
                        active.scenery = scenery_val;
                        active.store = store;
                        // Visual pages (id >= 32) were evicted by replace_models; keep static pages (< 32).
                        active.loaded_pages.retain(|&id| id < 32);
                        active.virtual_cache.clear();
                        let r = active.view.spatial_mut().expect("spatial");
                        upload_mesh_pages(
                            r,
                            &active.store,
                            &active.scenery,
                            &active.level_prefix,
                            &mut active.loaded_pages,
                            &held,
                            cancelled,
                            progress,
                        )?;
                        upload_fine_materials(
                            r,
                            &active.store,
                            &active.scenery,
                            &active.level_prefix,
                            compact,
                            cancelled,
                            progress,
                        )?;
                        active.fingerprints = next_fp;
                        ReloadTier::Models
                    }
                    Err(_) => self.reload_scene_or_full(
                        store,
                        &world_text,
                        world_val,
                        orders_bytes,
                        &scenery_text,
                        scenery_val,
                        foundation_bytes,
                        compact,
                        width,
                        height,
                        next_fp,
                        &held,
                        cancelled,
                        progress,
                    )?,
                }
            }
            ReloadTier::Scene if !planar => self.reload_scene_or_full(
                store,
                &world_text,
                world_val,
                orders_bytes,
                &scenery_text,
                scenery_val,
                foundation_bytes,
                compact,
                width,
                height,
                next_fp,
                &held,
                cancelled,
                progress,
            )?,
            ReloadTier::Materials | ReloadTier::Models | ReloadTier::Scene | ReloadTier::Full => {
                self.open_full(
                    store,
                    &world_text,
                    world_val,
                    orders_bytes,
                    &scenery_text,
                    scenery_val,
                    foundation_bytes,
                    planar,
                    compact,
                    width,
                    height,
                    next_fp,
                    &held,
                    cancelled,
                    progress,
                )?;
                ReloadTier::Full
            }
        };

        let renderer_report = self.active.as_ref().map(|a| a.view.report());
        Ok(build_load_status(
            warm,
            effective_tier,
            materials_reply.as_ref(),
            renderer_report.as_ref(),
        ))
    }

    /// Tier 5 (`reloaded: "scene"`): keep `wgpu::Device` & compiled WGSL `Programs`
    /// alive via `replace_scene_now` (inheriting unchanged GPU materials), falling
    /// back to Tier 7 (`open_full`) if the renderer rejects in-place replacement.
    #[allow(clippy::too_many_arguments)]
    fn reload_scene_or_full(
        &mut self,
        store: BuildStore,
        world_text: &str,
        world_val: Value,
        orders_bytes: Vec<u8>,
        scenery_text: &str,
        scenery_val: Value,
        foundation_bytes: Vec<u8>,
        compact: bool,
        width: u32,
        height: u32,
        next_fp: Fingerprints,
        held: &HashSet<u32>,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<ReloadTier> {
        let nav_tiles = read_nav_tiles(&store)?;
        let coarse = read_optional(&store, "materials/coarse.mat")?;
        let sky = read_optional(&store, "world.sky")?;
        let game = Game::with_navigation(world_text, &orders_bytes, &nav_tiles)?;

        let scene_result = if let Some(active) = self.active.as_mut()
            && let Some(r) = active.view.spatial_mut()
        {
            let staged = r
                .prepare_level_now(
                    &game,
                    String::new(),
                    scenery_text.to_owned(),
                    foundation_bytes.clone(),
                    coarse.clone().unwrap_or_default(),
                    sky.clone().unwrap_or_default(),
                )
                .and_then(|prepared| r.commit_level(&game, prepared));
            match staged {
                Ok(_) => Some(Ok(())),
                Err(_) => Some(
                    r.replace_scene_now(
                        &game,
                        scenery_text,
                        &foundation_bytes,
                        coarse.as_deref(),
                        sky.as_deref(),
                    )
                    .map(|_| ()),
                ),
            }
        } else {
            None
        };

        if let Some(Ok(())) = scene_result {
            let active = self.active.as_mut().expect("warm active");
            let opening = game.save();
            let (levels_index, cells) = load_levels_meta(&store, &world_val)?;
            let opening_level = parse(&game.level_status())["id"].as_str().map(String::from);

            active.game = game;
            active.opening = opening;
            active.world = world_val;
            active.orders = orders_bytes;
            active.nav_tiles = nav_tiles;
            active.scenery = scenery_val;
            active.store = store;
            active.loaded_pages.clear();
            active.loaded_pages.insert(0);
            active.virtual_cache.clear();
            active.levels_index = levels_index;
            active.opening_level = opening_level.clone();
            active.current_level = opening_level;
            active.level_prefix.clear();
            active.cells = cells;

            let r = active.view.spatial_mut().expect("spatial");
            upload_scene_streams(
                r,
                &active.store,
                &active.world,
                &active.scenery,
                &active.level_prefix,
                compact,
                &mut active.loaded_pages,
                held,
                cancelled,
                progress,
                false, // sky already installed by replace_scene_now
            )?;
            active.fingerprints = next_fp;
            return Ok(ReloadTier::Scene);
        }

        // Fall back to full reopen if in-place scene swap failed.
        self.open_full(
            store,
            world_text,
            world_val,
            orders_bytes,
            scenery_text,
            scenery_val,
            foundation_bytes,
            false,
            compact,
            width,
            height,
            next_fp,
            held,
            cancelled,
            progress,
        )?;
        Ok(ReloadTier::Full)
    }

    #[allow(clippy::too_many_arguments)]
    fn open_full(
        &mut self,
        store: BuildStore,
        world_text: &str,
        world_val: Value,
        orders_bytes: Vec<u8>,
        scenery_text: &str,
        scenery_val: Value,
        foundation_bytes: Vec<u8>,
        planar: bool,
        compact: bool,
        width: u32,
        height: u32,
        next_fp: Fingerprints,
        held: &HashSet<u32>,
        cancelled: &AtomicBool,
        progress: &ProgressTracker,
    ) -> Res<()> {
        // Drop previous renderer before opening a fresh device.
        self.active = None;
        let nav_tiles = read_nav_tiles(&store)?;
        let game = Game::with_navigation(world_text, &orders_bytes, &nav_tiles)?;
        let opening = game.save();
        let (levels_index, cells) = load_levels_meta(&store, &world_val)?;
        let opening_level = parse(&game.level_status())["id"].as_str().map(String::from);

        let mut loaded_pages = HashSet::new();
        #[cfg(test)]
        card_turn::take();
        let view = if planar {
            let mut r = PlanarRenderer::open_headless(compact, width, height)?;
            if store.has("interface.pui") {
                let pack = store.read("interface.pui")?;
                r.interface_load(&pack)?;
            }
            HeadlessView::Planar(Box::new(r))
        } else {
            let coarse = read_optional(&store, "materials/coarse.mat")?;
            progress.step_tick();
            // Render raw 3D scene without requiring `interface.pui` (DOM-shell parity with tools/preview.mjs).
            // A still waits for its textures, so it keeps them whole whatever the
            // pool. Otherwise a picture would depend on this machine's memory.
            let mut r = Renderer::open_headless(
                &game,
                scenery_text,
                compact,
                width,
                height,
                1.0,
                false,
                None,
                Some(r#"{"wholeTextures":true}"#.into()),
                None,
                render::Level {
                    base: foundation_bytes,
                    coarse,
                },
            )?;
            loaded_pages.insert(0);
            upload_scene_streams(
                &mut r,
                &store,
                &world_val,
                &scenery_val,
                "",
                compact,
                &mut loaded_pages,
                held,
                cancelled,
                progress,
                true,
            )?;
            HeadlessView::Spatial(Box::new(r))
        };

        let interface_sha = store.sha256("interface.pui");
        let virtual_cache_limit =
            VIRTUAL_PAGE_CACHE_LIMIT.max(crate::runtime::virtual_cache_limit(&world_val["game"]["budgets"]));
        self.active = Some(Active {
            view,
            game,
            opening,
            world: world_val,
            orders: orders_bytes,
            nav_tiles,
            scenery: scenery_val,
            store,
            fingerprints: next_fp,
            interface_sha,
            loaded_pages,
            virtual_cache: VirtualPageCache::new(virtual_cache_limit),
            levels_index,
            opening_level: opening_level.clone(),
            current_level: opening_level,
            level_prefix: String::new(),
            cells,
        });
        Ok(())
    }
}

/// Build the `load_scene` status payload, preserving legacy `{warm, loaded, reloaded}`
/// fields and defensively forwarding Phase 2 per-Master compile telemetry from
/// `replace_materials_now` and `renderer.report()["customMaterials"]`.
fn build_load_status(
    warm: bool,
    effective_tier: ReloadTier,
    materials_reply: Option<&Value>,
    renderer_report: Option<&Value>,
) -> Value {
    let mut out = json!({
        "warm": warm,
        "loaded": effective_tier == ReloadTier::Full,
        "reloaded": effective_tier.as_str(),
    });
    let Some(obj) = out.as_object_mut() else {
        return out;
    };
    if let Some(reply) = materials_reply.and_then(Value::as_object) {
        for key in [
            "pipelinesRebuilt",
            "basePipelinesRebuilt",
            "customMastersCompiled",
            "customMastersCached",
            "customCompileMs",
            "texturesReused",
        ] {
            if let Some(v) = reply.get(key)
                && !v.is_null()
            {
                obj.insert(key.to_string(), v.clone());
            }
        }
    }
    let custom_materials = renderer_report
        .and_then(|r| r.get("customMaterials"))
        .filter(|v| v.is_object())
        .or_else(|| {
            materials_reply
                .and_then(|r| r.get("customMaterials"))
                .filter(|v| v.is_object())
        });
    if let Some(cm) = custom_materials {
        obj.insert("customMaterials".to_string(), cm.clone());
    }
    out
}

pub(super) fn read_optional(store: &BuildStore, name: &str) -> Res<Option<Vec<u8>>> {
    if store.has(name) {
        store.read(name).map(Some)
    } else {
        Ok(None)
    }
}

fn read_nav_tiles(store: &BuildStore) -> Res<Vec<u8>> {
    let key = world::levels::stream::cooked::FILE;
    if store.has(key) {
        store.read(key)
    } else {
        Ok(Vec::new())
    }
}

fn load_levels_meta(store: &BuildStore, world_val: &Value) -> Res<(Option<Value>, Option<StreamedCellFeed>)> {
    if world_val["game"]["play"]["levels"].is_null() || !store.has("levels.json") {
        return Ok((None, None));
    }
    let index = parse(&store.text("levels.json")?);
    let cells = (!index["stream"].is_null()).then(|| StreamedCellFeed::new(&index));
    Ok((Some(index), cells))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upload_scene_streams(
    renderer: &mut Renderer,
    store: &BuildStore,
    world_val: &Value,
    scenery_val: &Value,
    prefix: &str,
    compact: bool,
    loaded_pages: &mut HashSet<u32>,
    held: &HashSet<u32>,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
    upload_sky: bool,
) -> Res<()> {
    if upload_sky {
        let sky_key = format!("{prefix}world.sky");
        if (world_val["game"]["environment"]["sky"]["asset"].is_string() || store.has(&sky_key))
            && store.has(&sky_key)
        {
            let sky_bytes = store.read(&sky_key)?;
            renderer.sky(&sky_bytes)?;
            progress.step_tick();
        }
    }
    let bg_key = format!("{prefix}background.sky");
    if !compact
        && scenery_val["backgroundWidth"]
            .as_f64()
            .is_some_and(|w| w != 0.0)
        && store.has(&bg_key)
    {
        let raw = store.read(&bg_key)?;
        let decoded = render::prepare_background(&raw)?;
        let packet = Packet::new(decoded);
        let mut offset = 0u32;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            offset = renderer.background_slice(&packet, offset)?;
            if offset == 0 {
                break;
            }
        }
        progress.step_tick();
    }
    upload_fine_materials(renderer, store, scenery_val, prefix, compact, cancelled, progress)?;
    upload_mesh_pages(
        renderer,
        store,
        scenery_val,
        prefix,
        loaded_pages,
        held,
        cancelled,
        progress,
    )?;
    Ok(())
}

fn upload_fine_materials(
    renderer: &mut Renderer,
    store: &BuildStore,
    scenery_val: &Value,
    prefix: &str,
    compact: bool,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let resident = renderer.resident_materials();
    let base_edge: u32 = if compact { 256 } else { 512 };
    for m in scenery_val["materials"].as_array().into_iter().flatten() {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let Some(slot) = m["slot"].as_u64().map(|v| v as u32) else {
            continue;
        };
        let have = resident.get(slot as usize).copied().unwrap_or(0);
        let detail_edge = if compact {
            0
        } else {
            m["detailEdge"].as_u64().unwrap_or(0) as u32
        };
        if have < base_edge {
            let key = format!("{prefix}materials/{slot}-{base_edge}.mat");
            if store.has(&key) {
                let raw = store.read(&key)?;
                renderer.materials(&raw)?;
                progress.step_tick();
            }
        }
        if detail_edge > base_edge && have < detail_edge {
            let key = format!("{prefix}materials/{slot}-{detail_edge}.mat");
            if store.has(&key) {
                let raw = store.read(&key)?;
                let format = renderer.virtual_format();
                if let Ok(prepared) = render::prepare_tile(&raw, format, None) {
                    let packet = Packet::new(prepared);
                    let mut offset = 0u32;
                    loop {
                        offset = renderer.material_slice(slot, detail_edge, &packet, offset)?;
                        if offset == 0 {
                            break;
                        }
                    }
                } else {
                    renderer.materials(&raw)?;
                }
                progress.step_tick();
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upload_mesh_pages(
    renderer: &mut Renderer,
    store: &BuildStore,
    scenery_val: &Value,
    prefix: &str,
    loaded_pages: &mut HashSet<u32>,
    held: &HashSet<u32>,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    // Whole detail levels and baked light have a place of their own beside the pool, unless only
    // cells place their model.
    let whole: HashSet<u32> = scenery_val["visuals"]["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["page"].is_null())
        .filter_map(|m| m["detail"]["page"].as_u64())
        .chain(scenery_val["visuals"]["light"]["page"].as_u64())
        .map(|id| id as u32)
        .collect();
    let page = |p: &Value| {
        let id = p["id"].as_u64()? as u32;
        let key = format!("{prefix}scenery/{}.mesh", p["name"].as_str()?);
        (id != 0 && !loaded_pages.contains(&id) && !held.contains(&id) && store.has(&key)).then_some((id, key))
    };
    let wanted: Vec<_> = scenery_val["pages"].as_array().into_iter().flatten().filter_map(page).collect();
    let (mut full, mut rest) = (false, wanted.as_slice());
    while !rest.is_empty() {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        // The pool is full. Views ask for the rest as they need it.
        let use_for = |p: &&(u32, String)| !full || whole.contains(&p.0);
        let (now, later) = rest.split_at(rest.len().min(READ_AHEAD));
        for (id, ready) in read_pages(renderer, store, now.iter().filter(use_for)) {
            if !full || whole.contains(&id) {
                full |= !install_page(renderer, id, ready?, loaded_pages)?;
                progress.step_tick();
            }
        }
        rest = later;
    }
    Ok(())
}

/// Pages that are decoded before the first of them is uploaded.
const READ_AHEAD: usize = 64;
/// Read, check and decode pages on several threads. They come in the order asked for.
fn read_pages<'a>(
    renderer: &Renderer,
    store: &BuildStore,
    pages: impl Iterator<Item = &'a (u32, String)>,
) -> Vec<(u32, Res<render::ReadyPage>)> {
    let jobs: Vec<_> = pages.map(|(id, key)| (*id, key, renderer.page_reader(*id))).collect();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = vec![];
        while let Some((id, key, reader)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            let ready = reader.as_ref().map_err(String::clone).and_then(|r| r.read(&store.read(key)?));
            done.push((*id, ready));
        }
        done
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(jobs.len());
    let mut done: HashMap<_, _> = std::thread::scope(|s| {
        let others: Vec<_> = (1..threads).map(|_| s.spawn(work)).collect();
        let mut done = work();
        others.into_iter().for_each(|t| done.extend(t.join().expect("a page reader stopped")));
        done.into_iter().collect()
    });
    jobs.iter().filter_map(|(id, ..)| done.remove_entry(id)).collect()
}

/// Whether the scene has mesh pages that its pool doesn't hold.
pub(super) fn more_pages(scenery: &Value, loaded_pages: &HashSet<u32>) -> bool {
    scenery["pages"].as_array().is_some_and(|p| loaded_pages.len() < p.len())
}

/// Give the renderer a page. False when its pool had no room for it.
fn install_page(renderer: &mut Renderer, id: u32, page: render::ReadyPage, loaded_pages: &mut HashSet<u32>) -> Res<bool> {
    renderer.install_page(page)?;
    renderer.finish_fitting();
    loaded_pages.insert(id);
    // Pages that made room for this one, or this one itself.
    for gone in renderer.released() {
        loaded_pages.remove(&gone);
    }
    Ok(loaded_pages.contains(&id))
}

/// Load the pages that the last frames missed. Returns how many found room.
pub(super) fn serve_pages(
    renderer: &mut Renderer,
    store: &BuildStore,
    scenery: &Value,
    prefix: &str,
    loaded_pages: &mut HashSet<u32>,
) -> Res<usize> {
    for id in renderer.released() {
        loaded_pages.remove(&id);
    }
    let wanted: Vec<_> = renderer
        .requests()
        .into_iter()
        .filter(|id| !loaded_pages.contains(id))
        .filter_map(|id| Some((id, page_file(scenery, prefix, id).filter(|key| store.has(key))?)))
        .collect();
    let mut served = 0;
    for pages in wanted.chunks(READ_AHEAD) {
        for (id, ready) in read_pages(renderer, store, pages.iter()) {
            if !install_page(renderer, id, ready?, loaded_pages)? {
                return Ok(served);
            }
            served += 1;
        }
    }
    Ok(served)
}

/// Synchronize multi-level scene assets when `levels.json` is active and the
/// simulation moved to another level.
pub(super) fn sync_active_level(
    active: &mut Active,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let landed = parse(&active.game.level_status())["id"]
        .as_str()
        .map(String::from);
    if landed == active.current_level {
        return Ok(());
    }
    let Some(to) = landed else {
        return Ok(());
    };
    let Some(index) = active.levels_index.clone() else {
        return Err("Level changed. Use view.diagnose for a level transition.".into());
    };
    // In a streamed world, all cells share the opening shell; StreamedCellFeed streams cells.
    if !index["stream"].is_null() {
        active.current_level = Some(to);
        return Ok(());
    }
    let Some(prefix) = index["scenes"][&to].as_str().map(String::from) else {
        return Err("Level changed. Use view.diagnose for a level transition.".into());
    };
    let raw = active.store.text(&format!("{prefix}scenery.json"))?;
    let scenery_val: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid level scenery: {e}"))?;
    let base = crate::bundle::foundation(&scenery_val, &prefix, |name| active.store.read(name))?;
    let coarse = read_optional(&active.store, &format!("{prefix}materials/coarse.mat"))?
        .unwrap_or_default();
    let sky = read_optional(&active.store, &format!("{prefix}world.sky"))?.unwrap_or_default();
    let compact = active.fingerprints.profile == "compact";
    {
        let r = active
            .view
            .spatial_mut()
            .ok_or("Levels require the spatial renderer")?;
        let prepared = r.prepare_level_now(&active.game, to.clone(), raw, base, coarse, sky)?;
        r.commit_level(&active.game, prepared)?;
        active.loaded_pages.clear();
        active.loaded_pages.insert(0);
        active.virtual_cache.clear();
        let no_held = HashSet::new();
        upload_scene_streams(
            r,
            &active.store,
            &active.world,
            &scenery_val,
            &prefix,
            compact,
            &mut active.loaded_pages,
            &no_held,
            cancelled,
            progress,
            false,
        )?;
    }
    active.scenery = scenery_val;
    active.level_prefix = prefix;
    active.current_level = Some(to);
    Ok(())
}

pub(super) fn advance_to(
    game: &mut Game,
    tick: u32,
    phase: &str,
    total: u32,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    loop {
        let start = Instant::now();
        while game.tick() < tick && start.elapsed() < Duration::from_millis(250) {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            let from = game.tick();
            game.advance((tick - from).min(4))?;
            if game.tick() == from {
                return Ok(());
            }
        }
        if game.tick() >= tick {
            return Ok(());
        }
        progress.step_phase(phase, Some(u64::from(game.tick())), Some(u64::from(total)));
    }
}

fn replay_to(
    game: &mut Game,
    opening: &str,
    recording: Option<&Value>,
    tick: u32,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<()> {
    let Some(rec) = recording else {
        game.restore(opening)?;
        return advance_to(game, tick, "replay", tick, cancelled, progress);
    };
    if rec["epochs"].as_array().is_some_and(|e| !e.is_empty()) {
        game.restore(&rec.to_string())?;
    } else {
        let seed = rec["seed"].as_u64().ok_or("Missing recording seed")? as u32;
        let seat = rec["seat"].as_u64().unwrap_or(0) as u8;
        let rec_ticks = rec["ticks"].as_u64().ok_or("Missing recording ticks")? as u32;
        game.reset(seed, seat)?;
        for input in rec["inputs"].as_array().into_iter().flatten() {
            if let Some(raw) = input.as_str() {
                game.command(raw)?;
            } else {
                game.command(&input.to_string())?;
            }
        }
        advance_to(game, rec_ticks, "replay", rec_ticks, cancelled, progress)?;
        let played = parse(&game.save());
        for key in ["version", "simulation", "ticks", "digest", "integrity"] {
            if played[key] != rec[key] {
                return Err(format!("Recording mismatch: {key}"));
            }
        }
    }
    if rec["digest"].as_str() != Some(game.digest().as_str()) {
        return Err("Recording digest mismatch".into());
    }
    let rec_ticks = rec["ticks"].as_u64().unwrap_or(0) as u32;
    if tick > rec_ticks {
        return Err("Requested tick exceeds recording".into());
    }
    if rec_ticks.saturating_sub(tick) > 5000 {
        game.seek(0)?;
        advance_to(game, tick, "replay", tick, cancelled, progress)?;
    } else {
        game.seek(tick)?;
    }
    Ok(())
}

pub(super) fn pose(
    game: &mut Game,
    opening: &str,
    recording: Option<&Value>,
    tick: u32,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<String> {
    replay_to(game, opening, recording, tick, cancelled, progress)?;
    if game.tick() != tick {
        return Err(format!("Run ended at {}, requested {tick}", game.tick()));
    }
    Ok(game.digest())
}

/// What a camera may set beyond its pose, passed on as the player does.
fn follows_game(spec: &Value) -> bool {
    spec.is_null() || spec == "$game"
}
/// Whether the game has cut its camera since the picture of tick `shown`. Nothing of that picture
/// may show in the next one.
fn has_cut(game: &Game, shown: u32) -> bool {
    parse(&game.game_camera(1.0))["cut"] == true || parse(&game.missed_cuts(shown as i32))["camera"] == true
}

const LENS: [&str; 9] =
    ["nearMeters", "farMeters", "viewmodelFov", "viewmodelNearMeters", "viewmodel", "grade", "optics", "filmLights", "up"];

fn resolve_lens(world: &Value, game: &Game, spec: &Value, spatial: bool) -> Res<Value> {
    let cameras: Vec<&Value> = world["scene"]["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["components"]["Camera"].is_object())
        .collect();

    let mut cam = if follows_game(spec) {
        let gc = parse(&game.game_camera(1.0));
        if gc.is_object() { Some(gc) } else { None }
    } else {
        None
    };
    if cam.is_none() && spec.is_object() {
        cam = Some(spec.clone());
    }
    if cam.is_none() {
        let found = if spec.is_null() {
            cameras.first().copied()
        } else {
            let wanted = spec.as_str().unwrap_or_default();
            cameras
                .iter()
                .copied()
                .find(|e| e["id"].as_str() == Some(wanted))
        };
        match found {
            Some(c) => {
                let mut obj = c["components"]["Camera"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                obj.insert(
                    "eye".into(),
                    c["components"]["Transform"]["translation"].clone(),
                );
                cam = Some(Value::Object(obj));
            }
            None if !spatial => {
                return Ok(json!({"eye":[0.0,0.0,1.0],"target":[0.0,0.0,0.0],"fov":48.0,"roll":0.0}));
            }
            None => {
                let available: Vec<&str> = cameras
                    .iter()
                    .filter_map(|c| c["id"].as_str())
                    .collect();
                let label = spec
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| spec.to_string());
                return Err(format!(
                    "Unknown camera {label}. Available cameras: {}",
                    available.join(", ")
                ));
            }
        }
    }
    let cam = cam.unwrap();
    let vec3 = |v: &Value| -> Option<[f64; 3]> {
        let a = v.as_array().filter(|a| a.len() == 3)?;
        let x = a[0].as_f64().filter(|n| n.is_finite())?;
        let y = a[1].as_f64().filter(|n| n.is_finite())?;
        let z = a[2].as_f64().filter(|n| n.is_finite())?;
        Some([x, y, z])
    };
    let eye = vec3(&cam["eye"]);
    let target = vec3(&cam["target"]);
    let fov = cam["fov"].as_f64().unwrap_or(48.0);
    let roll = cam["roll"].as_f64().unwrap_or(0.0);
    let valid = match (eye, target) {
        (Some(e), Some(t)) => {
            let d = ((e[0] - t[0]).powi(2) + (e[1] - t[1]).powi(2) + (e[2] - t[2]).powi(2)).sqrt();
            d >= 0.001 && fov.is_finite() && (1.0..179.0).contains(&fov) && roll.is_finite()
        }
        _ => false,
    };
    if !valid {
        return Err(
            "Use distinct eye and target vectors with three numbers and a field of view in degrees"
                .into(),
        );
    }
    let mut lens = json!({
        "eye": eye.unwrap(),
        "target": target.unwrap(),
        "fov": fov,
        "roll": roll,
    });
    for key in LENS {
        if !cam[key].is_null() {
            lens[key] = cam[key].clone();
        }
    }
    Ok(lens)
}

pub(super) fn virtual_status(renderer: &Renderer) -> Option<Value> {
    let report = parse(&renderer.report());
    let vt = &report["virtualTexture"];
    (vt["enabled"] == true && vt["feedback"] == true).then(|| vt.clone())
}

pub(super) fn serve_tiles(
    renderer: &mut Renderer,
    store: &BuildStore,
    prefix: &str,
    cache: &mut VirtualPageCache,
) -> Res<Option<Vec<String>>> {
    if virtual_status(renderer).is_none() {
        return Ok(None);
    }
    renderer.pump();
    let wanted = renderer.virtual_requests();
    let format = renderer.virtual_format();
    let mut names = Vec::new();
    for &[slot, detail, x, y, mask] in wanted.as_chunks::<5>().0 {
        let name = format!("{prefix}materials/{slot}-v{detail}-{x}-{y}.mat");
        if !store.has(&name) {
            continue;
        }
        let page = match cache.get(&name) {
            Some(bytes) => bytes,
            None => {
                let bytes = store.read(&name)?;
                cache.insert(name.clone(), bytes.clone());
                bytes
            }
        };
        let prepared = render::prepare_virtual_page(&page, mask, format)?;
        renderer.virtual_tiles(slot, &prepared)?;
        names.push(name);
    }
    Ok(Some(names))
}

/// What a view waited for before its picture. Absent when nothing streams.
#[derive(Default)]
pub(super) struct Settled {
    tiles: Option<Value>,
    pages: Option<Value>,
    cells: Option<Value>,
    /// The report of a path-traced picture.
    trace: Option<Value>,
}

/// One path-traced picture of a capture: its settings, and how many of the
/// capture's pictures are finished.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "path-tracer"), allow(dead_code))]
pub(super) struct Trace<'a> {
    options: &'a Value,
    done: u64,
    of: u64,
    /// Where the buffers go that `passes` asks for, and the view's number.
    keep: (&'a Path, u64),
}
/// Leave one buffer of a view in the request's folder.
fn keep_layer(work: &Path, view: u64, name: &str, bytes: &[u8]) -> Res<()> {
    let path = work.join(format!("view-{view}-{name}.raw"));
    fs::write(&path, bytes).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}
/// How the numbers of a view's buffers are to be read: the camera's matrix
/// and the exposure of its picture.
fn layer_frame(report: &Value) -> Value {
    json!({"exposure": report["exposure"], "matrix": report["matrix"]})
}
/// A shipped player has no path tracer. The engine asks one that has.
#[cfg(not(feature = "path-tracer"))]
fn trace_view(_: &mut Renderer, _: &Game, _: Trace<'_>, _: &dyn Fn(&mut Renderer, bool) -> Res<()>, _: &AtomicBool, _: &ProgressTracker) -> Res<Value> {
    Err("this native player has no path tracer. Build the authoring player with ./scripts/native.sh, or set PSYCHOENGINE_PLAYER_BIN to one that has it".into())
}
/// Draw the frame at hand once more, sample it in short steps, each of which
/// may be the last, and draw it with the traced light. `present` draws, and
/// keeps the picture when its second argument is set.
#[cfg(feature = "path-tracer")]
fn trace_view(r: &mut Renderer, game: &Game, trace: Trace<'_>, present: &dyn Fn(&mut Renderer, bool) -> Res<()>, cancelled: &AtomicBool, progress: &ProgressTracker) -> Res<Value> {
    r.path_arm();
    present(r, false)?;
    let shown = sample_view(r, game, trace, cancelled, progress).and_then(|report| {
        r.path_show()?;
        present(r, true)?;
        Ok(report)
    });
    // The picture is in the capture by now.
    r.path_stop();
    shown
}
#[cfg(feature = "path-tracer")]
fn sample_view(r: &Renderer, game: &Game, trace: Trace<'_>, cancelled: &AtomicBool, progress: &ProgressTracker) -> Res<Value> {
    use super::diagnose::wait_on;
    let read = |text: String| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string());
    let before = render::broken_off::total();
    let mut report = read(wait_on(r, r.path_start(game, &trace.options.to_string()))?)?;
    while report["done"].is_null() {
        // The worker begins again, so more samples would be for nothing.
        if render::broken_off::total() != before {
            return Err(render::broken_off::WHY.into());
        }
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        report = read(wait_on(r, r.path_step(400.))?)?;
        let rows = report["size"][1].as_u64().unwrap_or(1);
        let wanted = report["wanted"].as_u64().unwrap_or(1);
        let at = report["samples"].as_u64().unwrap_or(0) * rows + report["row"].as_u64().unwrap_or(0);
        // Rows, so that a slow sample still counts as getting on.
        progress.step_phase("trace", Some(trace.done * wanted * rows + at), Some(trace.of * wanted * rows));
    }
    if let Some(o) = report.as_object_mut() {
        o.remove("row");
    }
    // The light first: a view of the surface is written over it.
    let names = || trace.options["passes"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let light = |name: &&str| matches!(*name, "color" | "direct" | "indirect" | "emission");
    for name in names().filter(light).chain(names().filter(|n| !light(n))) {
        let data = wait_on(r, r.path_pass(name))?;
        keep_layer(trace.keep.0, trace.keep.1, name, &data)?;
        progress.step_tick();
    }
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn draw_view_with_game(
    view: &mut HeadlessView,
    way: &mut Option<Way>,
    game: &mut Game,
    world: &Value,
    store: &BuildStore,
    prefix: &str,
    scenery: &Value,
    loaded_pages: &mut HashSet<u32>,
    virtual_cache: &mut VirtualPageCache,
    cells: &mut Option<StreamedCellFeed>,
    spec: &Value,
    tick: u32,
    count: u32,
    first: bool,
    cut: bool,
    clip: bool,
    jitter: bool,
    debug: u32,
    trace: Option<Trace<'_>>,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<(Image8, Value, Settled)> {
    advance_to(game, tick, "replay", tick, cancelled, progress)?;
    if game.tick() != tick {
        return Err(format!("Simulation ended before tick {tick}"));
    }
    let spatial = view.spatial().is_some();
    if let Some(r) = view.spatial_mut() {
        let start = first.then(|| history::start(tick));
        // The other passes do not show water or fire.
        let bare = debug != 0;
        history::follow(r, game, way, spec, &|game| resolve_lens(world, game, spec, true), start, bare, cancelled, progress)?;
    }
    let lens = resolve_lens(world, game, spec, spatial)?;

    let draws = count.max(1);
    let traced = trace.is_some();
    // With enough warmup frames the bounce light of a still comes to rest first, in frames
    // without a picture, unless it comes from the path tracer.
    let light = first && draws > LIGHT_SETTLE_WARMUP && !traced;
    let present_spatial = |r: &mut Renderer,
                           g: &Game,
                           reset: bool,
                           capture: bool,
                           dbg: u32,
                           settle: bool|
     -> Res<()> {
        let mut opts = lens.as_object().cloned().unwrap_or_default();
        opts.insert("scale".into(), json!(1.0));
        opts.insert("alpha".into(), json!(1.0));
        opts.insert("seconds".into(), json!(f64::from(tick) / 60.0));
        opts.insert("jitter".into(), json!(jitter));
        opts.insert("cut".into(), json!(reset || cut));
        opts.insert("clearGi".into(), json!(reset && (settle || !light)));
        opts.insert("settle".into(), json!(settle));
        if dbg != 0 {
            opts.insert("debug".into(), json!(dbg));
        }
        history::attach(way, &mut opts);
        if capture {
            r.request_capture();
        }
        if !r.draw(g, &Value::Object(opts).to_string())? {
            return Err("No frame presented".into());
        }
        r.pump();
        progress.step_tick();
        Ok(())
    };

    let mut settled = Settled::default();
    if first && let Some(r) = view.spatial_mut() {
        r.fresh_capture(clip)?;
    }
    // Every frame shows all of a streamed world that its camera can see.
    if let Some(feed) = cells && let Some(r) = view.spatial_mut() {
        let eye = std::array::from_fn(|i| lens["eye"][i].as_f64().unwrap_or(0.) as f32);
        let missing = feed.finish(&store.bundle, r, game, eye, CELL_SETTLE_LIMIT, || {
            if cancelled.load(Ordering::Acquire) { Err("Capture cancelled".into()) } else { Ok(()) }
        })?;
        progress.step_tick();
        settled.cells = Some(json!({"missing": missing, "settled": missing == 0}));
    }

    // A scene larger than its pool loads what each view needs.
    let paged = more_pages(scenery, loaded_pages);
    if first && let Some(r) = view.spatial_mut() {
        r.fresh_view();
    }
    if first && paged && let Some(r) = view.spatial_mut() {
        let (mut frames_drawn, mut pages, mut quiet, mut scale) = (0u32, 0, 0u32, 1.);
        while frames_drawn < PAGE_SETTLE_LIMIT && quiet < PAGE_SETTLE_CALM {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            present_spatial(r, game, frames_drawn == 0, false, 0, false)?;
            frames_drawn += 1;
            let served = serve_pages(r, store, scenery, prefix, loaded_pages)?;
            pages += served;
            quiet = if served > 0 || r.error_scale() != scale { 0 } else { quiet + 1 };
            scale = r.error_scale();
        }
        // A view that needs more than the pool holds settles on coarser clusters.
        let missing = r.requests().iter().filter(|id| !loaded_pages.contains(id)).count();
        settled.pages = Some(json!({
            "frames": frames_drawn,
            "pages": pages,
            "residentPages": loaded_pages.len(),
            "missingPages": missing,
            "errorScale": scale,
            "settled": quiet >= PAGE_SETTLE_CALM && missing == 0,
        }));
    }

    // Settle virtual tiles on the first draw of a view (beauty pass only).
    if first && let Some(r) = view.spatial_mut() && virtual_status(r).is_some() {
        let mut served = BTreeSet::new();
        let mut frames_drawn = 0u32;
        let mut quiet = 0u32;
        while frames_drawn < VIRTUAL_SETTLE_LIMIT && quiet < VIRTUAL_SETTLE_CALM {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            present_spatial(r, game, frames_drawn == 0, false, 0, false)?;
            frames_drawn += 1;
            let names = serve_tiles(r, store, prefix, virtual_cache)?.unwrap_or_default();
            let had_new = !names.is_empty();
            for name in names {
                served.insert(name);
            }
            let vt = virtual_status(r).unwrap_or(Value::Null);
            let missing = vt["missingTiles"].as_u64().unwrap_or(0);
            let staged = vt["staged"].as_u64().unwrap_or(0);
            if had_new || missing > 0 || staged > 0 {
                quiet = 0;
            } else {
                quiet += 1;
            }
        }
        let vt = virtual_status(r).unwrap_or(Value::Null);
        settled.tiles = Some(json!({
            "frames": frames_drawn,
            "pages": served.len(),
            "residentTiles": vt["residentTiles"],
            "missingTiles": vt["missingTiles"],
            "blurredLayers": vt["blurredLayers"],
            "settled": quiet >= VIRTUAL_SETTLE_CALM,
        }));
    }

    if light && let HeadlessView::Spatial(r) = view {
        for i in 0..LIGHT_SETTLE_LIMIT {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            present_spatial(r, game, i == 0, false, debug, true)?;
            if !r.light_settling() {
                break;
            }
        }
    }

    // A still that is warmed up at all also waits for its detail to settle.
    let (mut i, mut calm, mut is_last) = (0, 0, false);
    while !is_last {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let settled = !first || draws == 1 || calm >= DETAIL_SETTLE_CALM.min(draws - 1) || i >= draws + DETAIL_SETTLE_LIMIT;
        is_last = i + 1 >= draws && settled;
        let reset = first && i == 0;
        match view {
            HeadlessView::Spatial(r) => {
                present_spatial(r, game, reset, is_last && !traced, debug, false)?;
                calm = if r.settling() { 0 } else { calm + 1 };
            }
            HeadlessView::Planar(r) => {
                if is_last {
                    r.request_capture();
                }
                if !r.draw(game, r#"{"alpha":1.0}"#)? {
                    return Err("No frame presented".into());
                }
                r.pump();
                progress.step_tick();
                calm += 1;
            }
        }
        i += 1;
    }

    // Trace the frame just drawn, then draw it once more with that light.
    if let Some(trace) = trace {
        let r = view.spatial_mut().ok_or("pathTrace needs a scene with a perspective camera")?;
        let present = |r: &mut Renderer, keep: bool| present_spatial(r, game, false, keep, 0, false);
        settled.trace = Some(trace_view(r, game, trace, &present, cancelled, progress)?);
    }

    let image = view
        .take_capture()?
        .ok_or("No captured frame available after draw")?;
    if !first && let Some(r) = view.spatial_mut() {
        let _ = serve_tiles(r, store, prefix, virtual_cache)?;
        if paged {
            serve_pages(r, store, scenery, prefix, loaded_pages)?;
        }
    }
    Ok((image, lens, settled))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_view(
    active: &mut Active,
    way: &mut Option<Way>,
    spec: &Value,
    tick: u32,
    count: u32,
    first: bool,
    cut: bool,
    clip: bool,
    jitter: bool,
    debug: u32,
    trace: Option<Trace<'_>>,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<(Image8, Value, Settled)> {
    advance_to(&mut active.game, tick, "replay", tick, cancelled, progress)?;
    sync_active_level(active, cancelled, progress)?;
    draw_view_with_game(
        &mut active.view,
        way,
        &mut active.game,
        &active.world,
        &active.store,
        &active.level_prefix,
        &active.scenery,
        &mut active.loaded_pages,
        &mut active.virtual_cache,
        &mut active.cells,
        spec,
        tick,
        count,
        first,
        cut,
        clip,
        jitter,
        debug,
        trace,
        cancelled,
        progress,
    )
}

fn inspect_tile(
    view: &HeadlessView,
    game: &Game,
) -> Res<Value> {
    let report = view.report();
    let frame = view.frame_number();
    let tick = game.tick();

    let mut out = json!({
        "frame": frame,
        "tick": tick,
        "digest": game.digest(),
        "internal": report["internal"],
    });
    if report["notices"].as_array().is_some_and(|n| !n.is_empty()) {
        out["notices"] = report["notices"].clone();
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn run_sweep(
    active: &mut Active,
    req: &Value,
    series: &Value,
    status: Value,
    work: &Path,
    width: u32,
    height: u32,
    warmup: u32,
    jitter: bool,
    cancelled: &AtomicBool,
    progress: &ProgressTracker,
) -> Res<Value> {
    let series_rows = series.as_array().ok_or("Expected series array")?;
    let total: u64 = series_rows
        .iter()
        .map(|row| row["samples"].as_array().map_or(0, Vec::len) as u64)
        .sum();
    if total == 0 {
        return Err("Sweep has no samples".into());
    }
    progress.step_phase("frames", Some(0), Some(total));

    let default_seed = active.world["game"]["seed"].as_u64().unwrap_or(1) as u32;
    let mut interface = active.interface(None)?;

    let mut tiles: Vec<Value> = Vec::with_capacity(total as usize);
    let mut tile_images: Vec<(Vec<u8>, String)> = Vec::with_capacity(total as usize);

    for (index, row) in series_rows.iter().enumerate() {
        if cancelled.load(Ordering::Acquire) {
            return Err("Capture cancelled".into());
        }
        let seed = row["seed"]
            .as_u64()
            .map(|v| v as u32)
            .unwrap_or(default_seed);
        let seat = row["seat"].as_u64().unwrap_or(0) as u8;
        let commands = row["commands"].as_array().cloned().unwrap_or_default();

        // Series with a `state` override runs on a private Game instance so `active.game` stays intact.
        let mut override_game = if let Some(state_val) = row.get("state").filter(|v| !v.is_null()) {
            let mut scene = active.world.clone();
            if !scene["game"]["play"].is_object() {
                return Err("Changing initial state requires a scripted game".into());
            }
            scene["game"]["play"]["state"] = state_val.clone();
            Some(Game::with_navigation(
                &scene.to_string(),
                &active.orders,
                &active.nav_tiles,
            )?)
        } else {
            None
        };

        let game: &mut Game = match override_game.as_mut() {
            Some(g) => g,
            None => &mut active.game,
        };
        game.reset(seed, seat)?;
        for (ci, cmd) in commands.iter().enumerate() {
            let mut obj = Map::new();
            obj.insert("seat".into(), json!(seat));
            obj.insert("id".into(), json!(format!("sample-{ci}")));
            if let Some(cobj) = cmd.as_object() {
                for (k, v) in cobj {
                    obj.insert(k.clone(), v.clone());
                }
            }
            game.command(&Value::Object(obj).to_string())?;
        }

        let state_for_digest = row.get("state").cloned().unwrap_or(Value::Null);
        let command_digest = sha256_hex(
            serde_json::to_string(&json!([state_for_digest, commands]))
                .unwrap_or_default()
                .as_bytes(),
        );

        let samples = row["samples"].as_array().ok_or("Series missing samples")?;
        if let Some(host) = &mut interface {
            host.restart();
        }
        let mut way = None;
        for sample in samples {
            if cancelled.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            let spec = sample.get("camera").unwrap_or(&Value::Null);
            let tick = sample["tick"].as_u64().ok_or("Sample missing tick")? as u32;
            let label = sample["label"].as_str().unwrap_or_default().to_string();
            let spatial = active.view.spatial().is_some();
            let lens = |game: &Game| resolve_lens(&active.world, game, spec, spatial);
            history::along(&mut active.view, game, &way, spec, &lens, tick, |view, game, to| match &mut interface {
                Some(host) => host.advance(view.stage(), game, to, cancelled, progress),
                None => advance_to(game, to, "replay", tick, cancelled, progress),
            })?;

            let (image8, lens, settled) = draw_view_with_game(
                &mut active.view,
                &mut way,
                game,
                &active.world,
                &active.store,
                &active.level_prefix,
                &active.scenery,
                &mut active.loaded_pages,
                &mut active.virtual_cache,
                &mut active.cells,
                spec,
                tick,
                warmup + 1,
                true,
                false,
                false,
                jitter,
                0,
                None,
                cancelled,
                progress,
            )?;

            let stamp = inspect_tile(&active.view, game)?;
            let tile_idx = tiles.len();
            if stamp["tick"].as_u64() != Some(u64::from(tick)) {
                return Err("Sampled a different tick".into());
            }

            let png_bytes = encode_png(image8.width, image8.height, &image8.rgba)?;
            let tile_sha = sha256_hex(&png_bytes);
            let tile_path = work.join(format!("tile-{tile_idx}.png"));
            fs::write(&tile_path, &png_bytes)
                .map_err(|e| format!("Failed to write {}: {e}", tile_path.display()))?;
            tile_images.push((image8.rgba, label.clone()));

            let mut tile_entry = stamp.as_object().cloned().unwrap_or_default();
            tile_entry.insert("series".into(), json!(index));
            tile_entry.insert("seed".into(), json!(seed));
            tile_entry.insert("seat".into(), json!(seat));
            tile_entry.insert("label".into(), json!(label));
            tile_entry.insert("commandDigest".into(), json!(command_digest));
            tile_entry.insert("lens".into(), lens);
            tile_entry.insert("sha256".into(), json!(tile_sha));
            for (key, value) in [("virtualTiles", settled.tiles), ("geometryPages", settled.pages), ("streamedCells", settled.cells)] {
                if let Some(value) = value {
                    tile_entry.insert(key.into(), value);
                }
            }
            tiles.push(Value::Object(tile_entry));
            progress.step_phase("frames", Some(tiles.len() as u64), Some(total));
        }
    }

    let columns = (tiles.len() as u32).min(req["columns"].as_u64().unwrap_or(3) as u32).max(1);
    let sheet_inputs: Vec<(&[u8], &str)> = tile_images
        .iter()
        .map(|(rgba, label)| (rgba.as_slice(), label.as_str()))
        .collect();
    let (sheet_w, sheet_h, sheet_rgba) = compose_sweep_sheet(&sheet_inputs, width, height, columns)?;
    let sheet_png = encode_png(sheet_w, sheet_h, &sheet_rgba)?;
    fs::write(work.join("image.png"), &sheet_png)
        .map_err(|e| format!("Failed to write sweep image.png: {e}"))?;
    let thumb_jpg = encode_thumbnail(sheet_w, sheet_h, &sheet_rgba, 720, 500, 80)?;
    fs::write(work.join("thumb.jpg"), &thumb_jpg)
        .map_err(|e| format!("Failed to write sweep thumb.jpg: {e}"))?;

    let report = active.view.report();
    let device = report["device"].clone();
    let backend = device["backend"].as_str().unwrap_or("unknown");
    let browser = format!("native-wgpu/{backend}");
    let exposure = active.world["game"]["environment"]["exposure"].clone();
    let lenses: Vec<Value> = tiles.iter().map(|t| t["lens"].clone()).collect();
    let first_tick = tiles[0]["tick"].clone();

    let mut out = status;
    out["tiles"] = Value::Array(tiles);
    out["columns"] = json!(columns);
    out["warmup"] = json!(warmup);
    out["jitter"] = json!(jitter);
    out["resolution"] = json!([width, height]);
    out["device"] = device;
    out["exposure"] = exposure;
    out["tick"] = first_tick;
    out["lenses"] = Value::Array(lenses);
    out["browser"] = json!(browser);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fp() -> Fingerprints {
        Fingerprints {
            profile: "standard".into(),
            renderer: "spatial".into(),
            gpu_graph: "g1".into(),
            budgets: "b1".into(),
            fixed_scenery: "f1".into(),
            visuals: "v1".into(),
            materials: "m1".into(),
            sky: "s1".into(),
            world: "w1".into(),
            orders: "o1".into(),
            width: 1280,
            height: 720,
        }
    }

    #[test]
    fn hot_reload_tier_classification_covers_all_seven_tiers_and_orthogonal_resize() {
        let base = sample_fp();

        // Cold start -> Full
        assert_eq!(
            classify_reload(None, &base),
            ReloadPlan { tier: ReloadTier::Full, resize: false }
        );

        // Tier 1: Nothing changed
        assert_eq!(
            classify_reload(Some(&base), &base),
            ReloadPlan { tier: ReloadTier::None, resize: false }
        );

        // Tier 6 (orthogonal resize) + Tier 1
        let mut resized = base.clone();
        resized.width = 640;
        resized.height = 360;
        assert_eq!(
            classify_reload(Some(&base), &resized),
            ReloadPlan { tier: ReloadTier::None, resize: true }
        );

        // Tier 2: Only world.json or orders.psbc changed
        let mut world_only = base.clone();
        world_only.world = "w2".into();
        assert_eq!(
            classify_reload(Some(&base), &world_only),
            ReloadPlan { tier: ReloadTier::Game, resize: false }
        );
        let mut orders_and_resize = base.clone();
        orders_and_resize.orders = "o2".into();
        orders_and_resize.width = 1920;
        assert_eq!(
            classify_reload(Some(&base), &orders_and_resize),
            ReloadPlan { tier: ReloadTier::Game, resize: true }
        );

        // Tier 3: Only materials changed
        let mut mats = base.clone();
        mats.materials = "m2".into();
        assert_eq!(
            classify_reload(Some(&base), &mats),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );

        // Tier 4: Only visual models changed
        let mut models = base.clone();
        models.visuals = "v2".into();
        assert_eq!(
            classify_reload(Some(&base), &models),
            ReloadPlan { tier: ReloadTier::Models, resize: false }
        );

        // Tier 5: Static scenery, sky, or both visuals+materials changed
        let mut scenery = base.clone();
        scenery.fixed_scenery = "f2".into();
        assert_eq!(
            classify_reload(Some(&base), &scenery),
            ReloadPlan { tier: ReloadTier::Scene, resize: false }
        );
        let mut sky = base.clone();
        sky.sky = "s2".into();
        sky.height = 1080;
        assert_eq!(
            classify_reload(Some(&base), &sky),
            ReloadPlan { tier: ReloadTier::Scene, resize: true }
        );
        let mut both_vm = base.clone();
        both_vm.visuals = "v2".into();
        both_vm.materials = "m2".into();
        assert_eq!(
            classify_reload(Some(&base), &both_vm),
            ReloadPlan { tier: ReloadTier::Scene, resize: false }
        );

        // Tier 7: Custom GPU graph, budgets, standard<->compact profile, or spatial<->planar renderer
        let mut gpu = base.clone();
        gpu.gpu_graph = "g2".into();
        assert_eq!(
            classify_reload(Some(&base), &gpu),
            ReloadPlan { tier: ReloadTier::Full, resize: false }
        );
        let mut budgets = base.clone();
        budgets.budgets = "b2".into();
        assert_eq!(
            classify_reload(Some(&base), &budgets),
            ReloadPlan { tier: ReloadTier::Full, resize: false }
        );
        let mut compact = base.clone();
        compact.profile = "compact".into();
        assert_eq!(
            classify_reload(Some(&base), &compact),
            ReloadPlan { tier: ReloadTier::Full, resize: false }
        );
        let mut planar = base.clone();
        planar.renderer = "planar".into();
        assert_eq!(
            classify_reload(Some(&base), &planar),
            ReloadPlan { tier: ReloadTier::Full, resize: false }
        );
    }

    #[test]
    fn foundation_splitter_separates_fixed_scenery_from_visual_stream() {
        let mut mesh = Vec::new();
        for w in [0x4152_5431u32, 0, 2, 3, 1] {
            mesh.extend_from_slice(&w.to_le_bytes());
        }
        // 2 verts (64B) + 3 indices (12B) + 1 cluster (48B) = 124B fixed body (+ 20B header = 144B)
        mesh.extend(vec![0xAAu8; 124]);
        mesh.extend(b"VISUAL_PAYLOAD");
        let (fixed, visuals) = split_foundation_sections(&mesh);
        assert_eq!(fixed.len(), 144);
        assert_eq!(visuals, b"VISUAL_PAYLOAD");
    }

    #[test]
    fn strip_dynamic_world_ignores_lighting_weather_scripts_assets_and_camera_only_entities() {
        let a = json!({
            "scripts": {"rules": "return 1"},
            "assets": {"brick": {"format": "surface", "digest": "aaa"}},
            "ui": {"theme": "dark"},
            "game": {
                "seed": 1,
                "terrain": {"form": "flat", "surfaces": {"ground": "brick"}},
                "environment": {"sun": [0, 1, 0], "exposure": 1.0, "fog": 0.1, "waterY": 0.0},
                "play": {"state": {"hp": 10}, "audio": {"reverb": 0.1}}
            },
            "scene": {"entities": [
                {"id": "cam", "components": {"Transform": {"translation": [0, 5, 10]}, "Camera": {"target": [0, 0, 0]}}},
                {"id": "lamp", "components": {"Transform": {"translation": [0, 2, 0]}, "Light": {"lumens": 400}}},
                {"id": "box", "components": {"Transform": {"translation": [0, 0, 0]}, "Box": {}}}
            ]}
        });
        let b = json!({
            "scripts": {"rules": "return 2"},
            "assets": {"brick": {"format": "surface", "digest": "bbb"}},
            "ui": {"theme": "light"},
            "game": {
                "seed": 99,
                "terrain": {"form": "flat", "surfaces": {"ground": "stone"}},
                "environment": {"sun": [1, 0, 0], "exposure": 2.5, "fog": 0.8, "waterY": 0.0},
                "play": {"state": {"hp": 99}, "audio": {"reverb": 0.5}}
            },
            "scene": {"entities": [
                {"id": "cam", "components": {"Transform": {"translation": [5, 8, 12]}, "Camera": {"target": [1, 1, 1]}}},
                {"id": "lamp", "components": {"Transform": {"translation": [0, 2, 0]}, "Light": {"lumens": 400}}},
                {"id": "box", "components": {"Transform": {"translation": [0, 0, 0]}, "Box": {}}}
            ]}
        });
        assert_eq!(strip_dynamic_world(&a), strip_dynamic_world(&b));
        // Terrain shape and relief changes alter structural world hash -> Scene tier,
        // while terrain.surfaces (ground/cover material bindings) stay on the materials tier.
        let mut hills = a.clone();
        hills["game"]["terrain"]["form"] = json!("hills");
        hills["game"]["terrain"]["relief"] = json!(4.0);
        assert_ne!(strip_dynamic_world(&a), strip_dynamic_world(&hills));
        let mut ground = hills.clone();
        ground["game"]["terrain"]["surfaces"]["ground"] = json!("stone");
        ground["game"]["terrain"]["surfaces"]["cover"] = json!([{"material": "blades", "density": 2}]);
        assert_eq!(strip_dynamic_world(&hills), strip_dynamic_world(&ground));
        // Static entity transform changes structural world hash -> Scene tier
        let mut c = b.clone();
        c["scene"]["entities"][2]["components"]["Transform"]["translation"] = json!([1, 2, 3]);
        assert_ne!(strip_dynamic_world(&a), strip_dynamic_world(&c));
        // Point light lumens change structural world hash (GPU steady.lamps) -> Scene tier
        let mut d = b.clone();
        d["scene"]["entities"][1]["components"]["Light"]["lumens"] = json!(1200);
        assert_ne!(strip_dynamic_world(&a), strip_dynamic_world(&d));

        // Authoring materials, materialInstances, and materialFunctions must never alter
        // the structural world hash -> fixed_scenery stays untouched.
        let mut e = a.clone();
        e["materials"] = json!({
            "glow": {
                "roughness": 0.25,
                "surface": "var o = oe_surface(p); o.base = params.tint; return o;"
            }
        });
        e["materialInstances"] = json!({
            "glow_a": {"parent": "glow", "params": {"tint": "#0044ff"}}
        });
        e["materialFunctions"] = json!({
            "pulse": {"params": [], "returns": "f32", "body": "return 0.5;"}
        });
        assert_eq!(strip_dynamic_world(&a), strip_dynamic_world(&e));
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "pe_preview_session_{tag}_{}_{unique}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_sealed_bundle(dir: &Path, world: &Value, scenery: &Value, coarse: &[u8]) -> String {
        let world_bytes = serde_json::to_vec(world).unwrap();
        let scenery_bytes = serde_json::to_vec(scenery).unwrap();
        let orders_bytes = b"PSBC_TEST".to_vec();
        let foundation_bytes = b"FOUNDATION_TEST".to_vec();

        fs::create_dir_all(dir.join("scenery")).unwrap();
        fs::create_dir_all(dir.join("materials")).unwrap();
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("world.json", world_bytes),
            ("orders.psbc", orders_bytes),
            ("scenery.json", scenery_bytes),
            ("scenery/foundation.mesh", foundation_bytes),
            ("materials/coarse.mat", coarse.to_vec()),
        ];
        let mut manifest_files = Map::new();
        for (name, bytes) in &files {
            fs::write(dir.join(name), bytes).unwrap();
            manifest_files.insert(
                (*name).into(),
                json!({
                    "bytes": bytes.len(),
                    "sha256": sha256_hex(bytes),
                }),
            );
        }
        let manifest = json!({
            "schema": 1,
            "build": "stage-test",
            "renderer": "spatial",
            "files": manifest_files,
        });
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        fs::write(dir.join("manifest.json"), &manifest_bytes).unwrap();
        sha256_hex(&manifest_bytes)
    }

    fn resolve_for_bundle(
        dir: &Path,
        seal: &str,
        supplied_fp: Option<Value>,
        candidate_world: Option<&Value>,
        work_dir: Option<&Path>,
    ) -> (Fingerprints, String) {
        let mut req = json!({
            "dir": dir.to_string_lossy(),
            "build": "stage-test",
            "seal": seal,
        });
        if let Some(fp) = supplied_fp {
            req["fingerprints"] = fp;
        }
        if let (Some(cw), Some(work)) = (candidate_world, work_dir) {
            let cw_bytes = serde_json::to_vec(cw).unwrap();
            let orders_bytes = fs::read(dir.join("orders.psbc")).unwrap();
            fs::write(work.join("world.json"), &cw_bytes).unwrap();
            fs::write(work.join("orders.psbc"), &orders_bytes).unwrap();
            req["work"] = json!(work.to_string_lossy());
            req["candidate"] = json!({
                "parent": seal,
                "world": sha256_hex(&cw_bytes),
                "code": sha256_hex(&orders_bytes),
            });
        }
        let store = BuildStore::open(&req).unwrap();
        let world_bytes = store.read("world.json").unwrap();
        let orders_bytes = store.read("orders.psbc").unwrap();
        let world_val: Value = serde_json::from_slice(&world_bytes).unwrap();
        let scenery_val: Value = serde_json::from_str(&store.text("scenery.json").unwrap()).unwrap();
        let foundation_bytes = store.read("scenery/foundation.mesh").unwrap();
        let cooked_sha = cooked_materials_fingerprint(&store, &scenery_val);
        let fp = resolve_fingerprints(
            &req,
            &store,
            &world_bytes,
            &orders_bytes,
            &world_val,
            &scenery_val,
            &foundation_bytes,
            false,
            1280,
            720,
        );
        (fp, cooked_sha)
    }

    #[test]
    fn material_instance_and_asset_edits_classify_as_materials_tier_with_and_without_supplied_fingerprints() {
        let base_world = json!({
            "game": {
                "id": "mat-demo",
                "scene": "yard",
                "seed": 1,
                "environment": {"exposure": 1.0, "sky": {"asset": "noon"}}
            },
            "materials": {
                "glow": {
                    "roughness": 0.4,
                    "params": {
                        "tint": {"kind": "color", "default": "#ff2244"}
                    },
                    "surface": "var o = oe_surface(p); o.base = params.tint; return o;"
                }
            },
            "materialInstances": {
                "glow_a": {
                    "parent": "glow",
                    "params": {"tint": "#00ff00"}
                }
            },
            "materialFunctions": {
                "boost": {"params": [], "returns": "f32", "body": "return 1.0;"}
            },
            "scene": {
                "entities": [
                    {"id": "box", "components": {"Transform": {"translation": [0, 0, 0]}, "Box": {}}}
                ]
            }
        });
        let scenery = json!({
            "version": 1,
            "materials": [{"slot": 0, "id": "stone", "digest": "a".repeat(64), "flags": 0}],
            "pages": [],
            "visuals": {"models": [], "slots": []},
            "actors": []
        });
        let coarse = b"MAT1_COALESCE_FIXTURE";

        // --- Part A: Derived fingerprints (no req["fingerprints"] supplied) ---
        let base_dir = TempDir::new("mat_base");
        let base_seal = write_sealed_bundle(&base_dir.0, &base_world, &scenery, coarse);
        let (fp_base, cooked_base) = resolve_for_bundle(&base_dir.0, &base_seal, None, None, None);

        // 1. Tweaking a MaterialInstance parameter -> ReloadTier::Materials;
        //    fixed_scenery, visuals, sky, gpu_graph, and cooked texture fingerprint stay identical.
        let mut inst_world = base_world.clone();
        inst_world["materialInstances"]["glow_a"]["params"]["tint"] = json!("#0044ff");
        let inst_dir = TempDir::new("mat_inst");
        let inst_seal = write_sealed_bundle(&inst_dir.0, &inst_world, &scenery, coarse);
        let (fp_inst, cooked_inst) = resolve_for_bundle(&inst_dir.0, &inst_seal, None, None, None);
        assert_eq!(
            classify_reload(Some(&fp_base), &fp_inst),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_base.fixed_scenery, fp_inst.fixed_scenery);
        assert_eq!(fp_base.visuals, fp_inst.visuals);
        assert_eq!(fp_base.sky, fp_inst.sky);
        assert_eq!(fp_base.gpu_graph, fp_inst.gpu_graph);
        assert_ne!(fp_base.materials, fp_inst.materials);
        assert_eq!(cooked_base, cooked_inst);

        // 2. Tweaking a MaterialAsset scalar -> ReloadTier::Materials (NOT Scene or Full).
        let mut scalar_world = base_world.clone();
        scalar_world["materials"]["glow"]["roughness"] = json!(0.85);
        let scalar_dir = TempDir::new("mat_scalar");
        let scalar_seal = write_sealed_bundle(&scalar_dir.0, &scalar_world, &scenery, coarse);
        let (fp_scalar, _) = resolve_for_bundle(&scalar_dir.0, &scalar_seal, None, None, None);
        assert_eq!(
            classify_reload(Some(&fp_base), &fp_scalar),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_base.fixed_scenery, fp_scalar.fixed_scenery);
        assert_eq!(fp_base.gpu_graph, fp_scalar.gpu_graph);

        // 3. Tweaking a Master Material WGSL source -> ReloadTier::Materials (NOT Scene or Full).
        let mut wgsl_world = base_world.clone();
        wgsl_world["materials"]["glow"]["surface"] =
            json!("var o = oe_surface(p); o.base = params.tint * 0.5; return o;");
        let wgsl_dir = TempDir::new("mat_wgsl");
        let wgsl_seal = write_sealed_bundle(&wgsl_dir.0, &wgsl_world, &scenery, coarse);
        let (fp_wgsl, _) = resolve_for_bundle(&wgsl_dir.0, &wgsl_seal, None, None, None);
        assert_eq!(
            classify_reload(Some(&fp_base), &fp_wgsl),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_base.fixed_scenery, fp_wgsl.fixed_scenery);
        assert_eq!(fp_base.visuals, fp_wgsl.visuals);
        assert_eq!(fp_base.sky, fp_wgsl.sky);
        assert_eq!(fp_base.gpu_graph, fp_wgsl.gpu_graph);

        // --- Part B: Supplied stage.rs fingerprints + candidate world.json overrides ---
        let base_world_sha = sha256_hex(&serde_json::to_vec(&base_world).unwrap());
        let orders_sha = sha256_hex(b"PSBC_TEST");
        let supplied_for_world = |w: &Value| {
            let w_sha = sha256_hex(&serde_json::to_vec(w).unwrap());
            json!({
                "profile": "standard",
                "gpuGraph": "stage-gpu-1",
                "fixedScenery": "stage-fixed-1",
                "visuals": "stage-vis-1",
                // Base stage's materials hash stays pinned during candidate trials!
                "materials": "stage-mat-1",
                "sky": "stage-sky-1",
                "world": w_sha,
                "orders": orders_sha,
                "width": 1280,
                "height": 720,
            })
        };
        let supplied_base = json!({
            "profile": "standard",
            "gpuGraph": "stage-gpu-1",
            "fixedScenery": "stage-fixed-1",
            "visuals": "stage-vis-1",
            "materials": "stage-mat-1",
            "sky": "stage-sky-1",
            "world": base_world_sha,
            "orders": orders_sha,
            "width": 1280,
            "height": 720,
        });
        let (fp_sup_base, _) =
            resolve_for_bundle(&base_dir.0, &base_seal, Some(supplied_base), None, None);

        // 4. Candidate MaterialInstance param override with pinned base stage fingerprints
        //    MUST classify as ReloadTier::Materials (NOT ReloadTier::Game or ReloadTier::Scene).
        let work_inst = TempDir::new("work_inst");
        let (fp_sup_inst, cooked_sup_inst) = resolve_for_bundle(
            &base_dir.0,
            &base_seal,
            Some(supplied_for_world(&inst_world)),
            Some(&inst_world),
            Some(&work_inst.0),
        );
        assert_eq!(
            classify_reload(Some(&fp_sup_base), &fp_sup_inst),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_sup_base.fixed_scenery, fp_sup_inst.fixed_scenery);
        assert_eq!(fp_sup_base.visuals, fp_sup_inst.visuals);
        assert_eq!(fp_sup_base.sky, fp_sup_inst.sky);
        assert_eq!(fp_sup_base.gpu_graph, fp_sup_inst.gpu_graph);
        assert_ne!(fp_sup_base.materials, fp_sup_inst.materials);
        assert_eq!(cooked_base, cooked_sup_inst);

        // 5. Candidate MaterialAsset WGSL override with pinned base stage fingerprints
        //    MUST classify as ReloadTier::Materials (NOT Scene or Full).
        let work_wgsl = TempDir::new("work_wgsl");
        let (fp_sup_wgsl, _) = resolve_for_bundle(
            &base_dir.0,
            &base_seal,
            Some(supplied_for_world(&wgsl_world)),
            Some(&wgsl_world),
            Some(&work_wgsl.0),
        );
        assert_eq!(
            classify_reload(Some(&fp_sup_base), &fp_sup_wgsl),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_sup_base.fixed_scenery, fp_sup_wgsl.fixed_scenery);
        assert_eq!(fp_sup_base.gpu_graph, fp_sup_wgsl.gpu_graph);

        // 6. Control: candidate exposure-only override keeps ReloadTier::Game (not Materials).
        let mut exp_world = base_world.clone();
        exp_world["game"]["environment"]["exposure"] = json!(1.75);
        let work_exp = TempDir::new("work_exp");
        let (fp_sup_exp, _) = resolve_for_bundle(
            &base_dir.0,
            &base_seal,
            Some(supplied_for_world(&exp_world)),
            Some(&exp_world),
            Some(&work_exp.0),
        );
        assert_eq!(
            classify_reload(Some(&fp_sup_base), &fp_sup_exp),
            ReloadPlan { tier: ReloadTier::Game, resize: false }
        );
        assert_eq!(fp_sup_base.materials, fp_sup_exp.materials);

        // 7. Phase 2: editing `maxDisplacementMeters` on MaterialInstance or MaterialAsset
        //    classifies as ReloadTier::Materials (NOT Scene or Full), keeping cooked textures warm.
        let mut disp_inst_world = base_world.clone();
        disp_inst_world["materialInstances"]["glow_a"]["maxDisplacementMeters"] = json!(1.25);
        let work_disp_inst = TempDir::new("work_disp_inst");
        let (fp_sup_disp_inst, cooked_disp_inst) = resolve_for_bundle(
            &base_dir.0,
            &base_seal,
            Some(supplied_for_world(&disp_inst_world)),
            Some(&disp_inst_world),
            Some(&work_disp_inst.0),
        );
        assert_eq!(
            classify_reload(Some(&fp_sup_base), &fp_sup_disp_inst),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_sup_base.fixed_scenery, fp_sup_disp_inst.fixed_scenery);
        assert_eq!(fp_sup_base.visuals, fp_sup_disp_inst.visuals);
        assert_eq!(fp_sup_base.sky, fp_sup_disp_inst.sky);
        assert_eq!(fp_sup_base.gpu_graph, fp_sup_disp_inst.gpu_graph);
        assert_ne!(fp_sup_base.materials, fp_sup_disp_inst.materials);
        assert_eq!(cooked_base, cooked_disp_inst);

        let mut disp_mat_world = base_world.clone();
        disp_mat_world["materials"]["glow"]["maxDisplacementMeters"] = json!(0.5);
        let disp_mat_dir = TempDir::new("mat_disp_asset");
        let disp_mat_seal = write_sealed_bundle(&disp_mat_dir.0, &disp_mat_world, &scenery, coarse);
        let (fp_disp_mat, cooked_disp_mat) =
            resolve_for_bundle(&disp_mat_dir.0, &disp_mat_seal, None, None, None);
        assert_eq!(
            classify_reload(Some(&fp_base), &fp_disp_mat),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_base.fixed_scenery, fp_disp_mat.fixed_scenery);
        assert_eq!(cooked_base, cooked_disp_mat);

        // 8. Phase 2: editing `vertex` WGSL on a MaterialAsset classifies as ReloadTier::Materials
        //    (selective per-Master recompile via replace_materials_now, NOT Scene or Full).
        let mut vertex_world = base_world.clone();
        vertex_world["materials"]["glow"]["vertex"] = json!(
            "var o = oe_vertex(v); o.offset = v.normal * (0.2 * sin(v.seconds)); return o;"
        );
        let vertex_dir = TempDir::new("mat_vertex");
        let vertex_seal = write_sealed_bundle(&vertex_dir.0, &vertex_world, &scenery, coarse);
        let (fp_vertex, cooked_vertex) =
            resolve_for_bundle(&vertex_dir.0, &vertex_seal, None, None, None);
        assert_eq!(
            classify_reload(Some(&fp_base), &fp_vertex),
            ReloadPlan { tier: ReloadTier::Materials, resize: false }
        );
        assert_eq!(fp_base.fixed_scenery, fp_vertex.fixed_scenery);
        assert_eq!(fp_base.visuals, fp_vertex.visuals);
        assert_eq!(fp_base.sky, fp_vertex.sky);
        assert_eq!(fp_base.gpu_graph, fp_vertex.gpu_graph);
        assert_ne!(fp_base.materials, fp_vertex.materials);
        assert_eq!(cooked_base, cooked_vertex);
    }

    #[test]
    fn build_load_status_forwards_phase2_compile_telemetry_defensively() {
        let replace_reply = json!({
            "ok": true,
            "pipelinesRebuilt": true,
            "basePipelinesRebuilt": false,
            "customMastersCompiled": 1,
            "customMastersCached": 4,
            "customCompileMs": 14.25,
            "texturesReused": true,
            "customMaterials": {
                "activeMasters": 5,
                "cachedEntries": 5
            }
        });
        let report = json!({
            "device": {"backend": "Metal"},
            "customMaterials": {
                "activeMasters": 5,
                "cachedEntries": 6,
                "totalPipelines": 18,
                "cacheHits": 4,
                "cacheMisses": 1,
                "totalCompileMs": 14.25,
                "lastReconcileWallMs": 14.8,
                "dxilCache": {
                    "hits": 2,
                    "misses": 1,
                    "unsignedSkipped": 0,
                    "compileMs": 3.5,
                    "readMs": 0.4
                },
                "masters": [
                    {
                        "id": "wind_flag",
                        "masterId": "wind_flag",
                        "digest": "a".repeat(64),
                        "blend": "opaque",
                        "hasSurface": true,
                        "hasMask": false,
                        "hasVertex": true,
                        "maxDisplacementMeters": 0.5,
                        "pipelineCount": 4,
                        "compileMs": 14.25,
                        "cacheHit": false,
                        "dxilHits": 0,
                        "dxilMisses": 1,
                        "dxilCompileMs": 3.5
                    }
                ]
            }
        });

        // 1. Materials tier merges replace_materials_now reply + full report()["customMaterials"].
        let st = build_load_status(
            true,
            ReloadTier::Materials,
            Some(&replace_reply),
            Some(&report),
        );
        assert_eq!(st["warm"], true);
        assert_eq!(st["loaded"], false);
        assert_eq!(st["reloaded"], "materials");
        assert_eq!(st["pipelinesRebuilt"], true);
        assert_eq!(st["basePipelinesRebuilt"], false);
        assert_eq!(st["customMastersCompiled"], 1);
        assert_eq!(st["customMastersCached"], 4);
        assert_eq!(st["customCompileMs"], 14.25);
        assert_eq!(st["texturesReused"], true);
        // Prefer fuller renderer report()["customMaterials"] (cachedEntries == 6 vs 5).
        assert_eq!(st["customMaterials"]["cachedEntries"], 6);
        assert_eq!(st["customMaterials"]["dxilCache"]["hits"], 2);
        assert_eq!(st["customMaterials"]["masters"][0]["hasVertex"], true);

        // 2. Legacy / partial replace_materials_now reply without report customMaterials still parses safely.
        let partial_reply = json!({
            "ok": true,
            "pipelinesRebuilt": false,
            "customMaterials": {"activeMasters": 1}
        });
        let st_partial = build_load_status(
            true,
            ReloadTier::Materials,
            Some(&partial_reply),
            Some(&json!({"device": {"backend": "Metal"}})),
        );
        assert_eq!(st_partial["reloaded"], "materials");
        assert_eq!(st_partial["pipelinesRebuilt"], false);
        assert!(st_partial.get("basePipelinesRebuilt").is_none());
        assert_eq!(st_partial["customMaterials"]["activeMasters"], 1);

        // 3. Cold Full load with no replace_materials_now reply still forwards report()["customMaterials"].
        let st_full = build_load_status(false, ReloadTier::Full, None, Some(&report));
        assert_eq!(st_full["warm"], false);
        assert_eq!(st_full["loaded"], true);
        assert_eq!(st_full["reloaded"], "full");
        assert!(st_full.get("pipelinesRebuilt").is_none());
        assert_eq!(st_full["customMaterials"]["activeMasters"], 5);

        // 4. Planar renderer report without customMaterials leaves status strictly legacy-shaped.
        let st_planar = build_load_status(
            true,
            ReloadTier::Game,
            None,
            Some(&json!({"device": {"backend": "Metal"}})),
        );
        assert_eq!(
            st_planar,
            json!({"warm": true, "loaded": false, "reloaded": "game"})
        );
    }

    #[test]
    fn extract_delay_pages_reads_nested_diagnose_args_and_top_level() {
        assert!(extract_delay_pages(&json!({})).is_empty());
        assert_eq!(
            extract_delay_pages(&json!({"args": {"delayPages": [1, 32, 1]}})),
            HashSet::from([1u32, 32u32])
        );
        assert_eq!(
            extract_delay_pages(&json!({"delayPages": [2, 5]})),
            HashSet::from([2u32, 5u32])
        );
    }
}
