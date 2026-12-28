//! Fast native preview-cook and staging path.
//!
//! Materializes an immutable `.engine/preview-stages/stage-<hex>/` directory
//! directly for `psychoengine-player --preview-worker`, completely bypassing
//! `player_bg.wasm`, HTML/JS templates, gzip/Brotli compression, `pack::verify`,
//! and the `jobs` `build.create` queue.
use super::{pages::{self, Pages}, *};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{Mutex, atomic::{AtomicU64, Ordering}},
    time::SystemTime,
};
use world::Project;

const MAX_STAGES: usize = 16;
const MAX_CACHE_ENTRIES: usize = 16;
/// Bytes that the cooks of a project may take on disk. The stages share their blocks.
const MOST_BYTES: u64 = 8 << 30;
/// Of the manifest of a stage. A player that knows only 1 looks for every page in the stage.
pub(super) const SCHEMA: u32 = 2;
const COOK_INDEX: &str = ".cook-files.json";
const UI_META: &str = ".ui-meta.json";
/// How the name of an entry begins that is on its way out.
const OLD: &str = ".old-";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ComponentHashes {
    pub gpu_graph: String,
    pub fixed_scenery: String,
    pub visuals: String,
    pub materials: String,
    pub sky: String,
    pub audio: String,
    pub ui: String,
    pub cook_key: String,
    pub asset_hash: String,
}

#[derive(Clone, Debug)]
pub(super) struct PreparedStage {
    pub id: String,
    pub dir: PathBuf,
    pub seal: String,
    pub world_sha: String,
    pub orders_sha: String,
    pub hashes: ComponentHashes,
    #[cfg_attr(not(test), allow(dead_code))]
    pub cooked: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub exact_hit: bool,
}
impl PreparedStage {
    /// A file of the stage. Its folder may be a link, see `link_all`, which `project::local`
    /// refuses.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        ensure!(Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_))), "relative file name required");
        let data = match Pages::name(name) {
            Some(page) => self.dir.parent().map_or_else(|| Err(io::ErrorKind::NotFound.into()), |stages| Pages::beside(stages).read(page)),
            None => fs::read(self.dir.join(name)),
        };
        data.with_context(|| format!("read {name} of a preview"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedFile {
    bytes: u64,
    sha256: String,
    /// It is in the folder of the pages.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shared: bool,
}
/// Whether the folder of a stage or a cook has its own files, and the project the shared pages.
fn whole<'a>(dir: &Path, files: impl IntoIterator<Item = (&'a str, u64, bool)>) -> bool {
    let (shared, own): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.2);
    project::has_all(dir, own.into_iter().map(|(name, bytes, _)| (name, bytes)))
        && dir.parent().is_some_and(|all| Pages::beside(all).hold(shared.into_iter().filter_map(|(name, bytes, _)| Some((Pages::name(name)?, bytes)))))
}
fn manifest_files(manifest: &Value) -> impl Iterator<Item = (&str, u64, bool)> {
    let files = manifest["files"].as_object().into_iter().flatten();
    files.map(|(name, item)| (name.as_str(), item["bytes"].as_u64().unwrap_or(u64::MAX), item["shared"] == true))
}

/// Puts the pages of a cook into the folder that all cooks of the project share.
struct Share<'a> {
    pages: Pages,
    /// The folder of the cook.
    dir: &'a Path,
    files: Mutex<BTreeMap<String, CachedFile>>,
}
impl project::Keep for Share<'_> {
    fn keep(&self, made: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<()> {
        let mut shared = vec![];
        for (path, data) in std::mem::take(made) {
            let file = project::portable(path.strip_prefix(self.dir)?)?;
            if Pages::name(&file).is_some() { shared.push((file, data)) } else { made.push((path, data)) }
        }
        self.pages.store(&shared.iter().filter_map(|(file, data)| Some((Pages::name(file)?, data))).collect::<Vec<_>>())?;
        let files = pack::each(&shared, |(file, data)| Ok((file.clone(), CachedFile { bytes: data.len() as u64, sha256: pack::sha(data), shared: true })))?;
        self.files.lock().expect("pages of a cook").extend(files);
        art::work::let_go(shared);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedAudioFile {
    bytes: u64,
    sha256: String,
    digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedAudio {
    audio_limits: Value,
    files: BTreeMap<String, CachedAudioFile>,
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub(super) fn is_stage_id(id: &str) -> bool {
    id.strip_prefix("stage-")
        .is_some_and(|hex| hex.len() == 20 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn ensure_tables(sql: &rusqlite::Connection) -> Result<()> {
    sql.execute_batch(
        "CREATE TABLE IF NOT EXISTS preview_stage_state(
            session TEXT PRIMARY KEY,
            revision TEXT NOT NULL,
            stage_id TEXT NOT NULL,
            cook_key TEXT NOT NULL,
            asset_hash TEXT NOT NULL,
            gpu_graph_key TEXT NOT NULL,
            scenery_key TEXT NOT NULL,
            materials_key TEXT NOT NULL,
            visuals_key TEXT NOT NULL,
            sky_key TEXT NOT NULL,
            audio_key TEXT NOT NULL,
            ui_key TEXT NOT NULL,
            updated INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS preview_stages(
            id TEXT PRIMARY KEY,
            revision TEXT NOT NULL,
            manifest_sha256 TEXT NOT NULL,
            world_sha256 TEXT NOT NULL,
            orders_sha256 TEXT NOT NULL,
            hashes TEXT NOT NULL,
            created INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

fn sha_json<T: Serialize>(value: &T) -> Result<String> {
    Ok(pack::sha(&serde_json::to_vec(value)?))
}

fn unique_temp(parent: &Path, prefix: &str) -> Result<TempDir> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    store::private_dir(parent)?;
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = parent.join(format!(".tmp-{prefix}-{}-{nanos}-{seq}", std::process::id()));
    fs::create_dir(&path)?;
    Ok(TempDir(path))
}

fn install_dir(mut tmp: TempDir, dest: &Path, marker: &str) -> Result<()> {
    let src = std::mem::take(&mut tmp.0);
    let whole = dest.join(marker);
    // Folders arrive whole, so one without its marker is damaged.
    if dest.is_dir() && !whole.is_file() {
        let _ = fs::remove_dir_all(dest);
    }
    let done = fs::rename(&src, dest);
    if done.is_err() {
        let _ = fs::remove_dir_all(&src);
    }
    if whole.is_file() { Ok(()) } else { Ok(done?) }
}

fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::hard_link(src, dst).is_err() {
        fs::copy(src, dst)?;
    }
    Ok(())
}

/// Make `to` a copy of a folder that shares its blocks. False when the disk
/// can't, and then `to` doesn't exist.
#[cfg(target_os = "macos")]
pub fn clone_folder(from: &Path, to: &Path) -> Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let name = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
    let cloned = unsafe { libc::clonefile(name(from)?.as_ptr(), name(to)?.as_ptr(), 0) } == 0;
    if !cloned {
        // One that stopped halfway leaves a part.
        let _ = fs::remove_dir_all(to);
    }
    Ok(cloned)
}

/// Put a cook's files into an empty folder. A large scene has tens of
/// thousands, and each link takes a quarter of a millisecond on macOS, which
/// can clone a whole folder at once instead. On Windows each takes up to a
/// millisecond, so there the folders lead to those of the cook, see `leads`.
fn link_all(from: &Path, files: &BTreeMap<String, CachedFile>, to: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        fs::remove_dir(to)?;
        if clone_folder(from, to)? {
            fs::remove_file(to.join(COOK_INDEX))?;
            return Ok(());
        }
        fs::create_dir(to)?;
    }
    let mut files = files.iter().filter(|(_, file)| !file.shared).map(|(rel, _)| rel).collect::<Vec<_>>();
    #[cfg(windows)]
    {
        // A stage puts files of its own into `audio`, and they must not reach the cook.
        let folders = files.iter().filter_map(|rel| Some(rel.split_once('/')?.0)).filter(|f| *f != "audio").collect::<BTreeSet<_>>();
        let led = folders.into_iter().filter(|f| crate::junction::make(&from.join(f), &to.join(f)).is_ok()).collect::<BTreeSet<_>>();
        files.retain(|rel| rel.split_once('/').is_none_or(|(folder, _)| !led.contains(folder)));
    }
    for folder in files.iter().filter_map(|rel| Path::new(rel).parent()).collect::<BTreeSet<_>>() {
        fs::create_dir_all(to.join(folder))?;
    }
    pack::each_of(&files, pack::NAMING, |rel| link_or_copy(&from.join(rel), &to.join(rel)))?;
    Ok(())
}
/// The cook that folders of this stage lead to, if any do.
fn cook_of(stage: &Path) -> Option<PathBuf> {
    let led = fs::read_dir(stage).ok()?.flatten().find(|e| e.file_type().is_ok_and(|t| t.is_symlink()))?;
    Some(fs::read_link(led.path()).ok()?.parent()?.to_owned())
}
/// Whether a stage still has its cook, and in its own project. Cooks go whole, see `discard`.
/// Some programs copy a project with its links, and those lead to the cooks of the original,
/// which doesn't know that somebody else uses them.
fn leads(stage: &Path) -> bool {
    let ours = || stage.parent()?.with_file_name("preview-cache").canonicalize().ok();
    cook_of(stage).is_none_or(|cook| {
        cook.join(COOK_INDEX).is_file() && cook.parent().and_then(|p| p.canonicalize().ok()).is_some_and(|p| Some(p) == ours())
    })
}
/// The names of the cooks that stages lead to, also those of stages that are being made.
/// `caches` is the folder of the cooks.
fn cooks_in_use(caches: &Path) -> BTreeSet<String> {
    let folders = [STAGES, LOOSE].map(|stages| fs::read_dir(caches.with_file_name(stages)));
    let cooks = folders.into_iter().flatten().flatten().flatten().filter_map(|stage| cook_of(&stage.path()));
    cooks.filter_map(|cook| Some(cook.file_name()?.to_str()?.to_owned())).collect()
}
/// Remove an entry of a cache folder. It loses its name first, so that nobody finds half of
/// it, also if this process is stopped. False if it is in use, which only Windows says.
fn discard(path: &Path) -> bool {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if !path.is_dir() {
        return fs::remove_file(path).is_ok();
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let old = path.with_file_name(format!("{OLD}{name}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    if fs::rename(path, &old).is_err() {
        return false;
    }
    let _ = fs::remove_dir_all(&old);
    true
}
/// Remove what a process that was stopped left in a cache folder.
fn sweep(dir: &Path) {
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for item in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = item.file_name();
        let name = name.to_string_lossy();
        let aged = || item.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > day));
        if name.starts_with(OLD) || name.starts_with(".tmp-") && aged() {
            let _ = fs::remove_dir_all(item.path());
        }
    }
}

fn touch_mtime(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn walk_files(base: &Path, dir: &Path, out: &mut BTreeMap<String, CachedFile>) -> Result<()> {
    let mut found = vec![];
    list_files(base, dir, &mut found)?;
    out.extend(pack::each(&found, |(rel, path)| {
        let data = fs::read(path)?;
        Ok((
            rel.clone(),
            CachedFile {
                bytes: data.len() as u64,
                sha256: pack::sha(&data),
                shared: false,
            },
        ))
    })?);
    Ok(())
}

fn list_files(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        ensure!(!meta.file_type().is_symlink(), "unexpected symlink in cooked stage");
        if meta.file_type().is_dir() {
            list_files(base, &path, out)?;
        } else if meta.file_type().is_file() {
            let rel = path
                .strip_prefix(base)
                .context("relative stage path")?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path));
        }
    }
    Ok(())
}

fn controlled(p: &Project, entity: &world::Entity) -> bool {
    let mut visited = BTreeSet::new();
    let mut current = Some(entity);
    while let Some(e) = current {
        if e.components.driver.is_some() || e.components.body.is_some() {
            return true;
        }
        if !visited.insert(e.id.as_str()) {
            return true;
        }
        current = e.parent.as_deref().and_then(|id| p.by_id(id));
    }
    false
}

fn prop_ancestors(p: &Project) -> BTreeSet<&str> {
    let mut ids = BTreeSet::new();
    for e in &p.scene.entities {
        if e.components.prop.is_none() {
            continue;
        }
        let mut current = Some(e);
        while let Some(node) = current {
            if !ids.insert(node.id.as_str()) {
                break;
            }
            current = node.parent.as_deref().and_then(|id| p.by_id(id));
        }
    }
    ids
}

/// Returns `(cooked_materials, materials)`:
/// - `cooked_materials` hashes inputs that affect cooked `.mat` files and `scenery.json`
///   (`surface` assets, terrain/level surface slots, plugin material bindings, and the set
///   of surface asset IDs referenced by `materials` / `material_instances`).
/// - `materials` additionally includes `p.materials`, `p.material_instances`, and
///   `p.material_functions` so pure `MaterialAsset` / `MaterialInstance` param or WGSL
///   edits skip `levels::cook` (`cook_key` unchanged -> `cooked == false`) while
///   invalidating `ComponentHashes.materials` for warm `ReloadTier::Materials` updates.
pub(super) fn materials_hashes(p: &Project) -> Result<(String, String)> {
    let level_cfg = world::levels::config(p);
    let surface_assets: BTreeMap<_, _> = p
        .assets
        .iter()
        .filter(|(_, a)| a.format == "surface")
        .map(|(id, a)| (id.as_str(), (&a.digest, a.bytes, &a.settings)))
        .collect();
    let level_surfaces: BTreeMap<_, _> = level_cfg
        .map(|c| {
            c.scenes
                .iter()
                .map(|(name, level)| {
                    (
                        name.as_str(),
                        level.terrain.as_ref().and_then(|t| t.surfaces.as_ref()),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let referenced_material_surfaces = world::materials::referenced_surfaces_in_project(p);
    let cooked_materials = sha_json(&(
        &surface_assets,
        &p.game.terrain().surfaces,
        &level_surfaces,
        &referenced_material_surfaces,
    ))?;
    let materials = sha_json(&(
        &cooked_materials,
        &p.materials,
        &p.material_instances,
        &p.material_functions,
    ))?;
    Ok((cooked_materials, materials))
}

/// Compute separate deterministic SHA-256 component hashes for incremental preview
/// caching and warm worker resource diffing.
pub(super) fn component_hashes(p: &Project) -> Result<ComponentHashes> {
    let gpu_graph = if p.game.gpu.is_none() && p.game.plugin_configs.is_empty() {
        String::new()
    } else {
        sha_json(&(&p.game.gpu, &p.game.plugin_configs))?
    };

    let geom_budget = p.budgets().geometry;
    let level_cfg = world::levels::config(p);
    let streamed = world::levels::stream::enabled(p);

    // 1. Fixed scenery: terrain + static scenery/entities + level layout + referenced scenery meshes.
    // Excludes scripts, gameplay state, non-sky environment lighting, camera-only transforms,
    // and dynamic light intensity/color/spot changes so those edits take the zero-cook fast path.
    let prop_ids = prop_ancestors(p);
    let mut prop_assets = BTreeSet::new();
    let mut gas = BTreeMap::new();
    for e in &p.scene.entities {
        if let Some(g) = &e.components.gas {
            let source = p.assets.get(&g.asset).map(|a| (&a.format, &a.digest, a.bytes));
            gas.insert(e.id.as_str(), (g, source));
        }
        if let Some(asset) = e.components.prop.as_ref().and_then(|v| v.asset.as_deref()) {
            prop_assets.insert(asset);
        }
    }
    let scenery_entities: Vec<_> = p
        .scene
        .entities
        .iter()
        .map(|e| {
            let prop_affected = prop_ids.contains(e.id.as_str());
            let light_baked = e
                .components
                .light
                .as_ref()
                .map(|l| (true, l.emissive.as_deref()));
            (
                &e.id,
                &e.parent,
                &e.tags,
                prop_affected.then_some(&e.components.transform),
                prop_affected.then_some(&e.components.prop),
                light_baked,
                streamed.then(|| {
                    (
                        &e.components.transform,
                        &e.components.body,
                        &e.components.collider,
                        &e.components.visual,
                        &e.components.driver,
                    )
                }),
            )
        })
        .collect();
    let scenery_assets: BTreeMap<_, _> = p
        .assets
        .iter()
        .filter(|(id, a)| {
            a.format == "prototype"
                || (matches!(a.format.as_str(), "glb" | "gltf" | "png")
                    && prop_assets.contains(id.as_str()))
        })
        .map(|(id, a)| (id.as_str(), (&a.format, &a.digest, a.bytes, &a.settings)))
        .collect();
    let foliage_surfaces: BTreeMap<_, _> = ["spruce-tip", "pine-spray", "beech-bark", "oak-leaves"]
        .into_iter()
        .map(|k| {
            (
                k,
                p.assets
                    .get(k)
                    .map(|a| (&a.format, &a.digest, a.bytes, &a.settings)),
            )
        })
        .collect();
    let fixed_scenery = sha_json(&(
        p.game.terrain(),
        p.game.environment.terrain_seed,
        p.game.environment.vegetation,
        p.game.environment.water_y,
        p.game.plugin_configs.get("ocean"),
        &geom_budget,
        &scenery_entities,
        &scenery_assets,
        &foliage_surfaces,
        level_cfg,
        streamed.then_some(&p.scene.prefabs),
    ))?;

    // Rebinding two live emitters can leave the set of resident clips
    // unchanged. Keep the binding and source together in the cook key.
    let fixed_scenery = if gas.is_empty() {
        fixed_scenery
    } else {
        sha_json(&(&fixed_scenery, gas))?
    };

    // 2. Visuals: entity visuals / animated models / actors + referenced model/actor asset hashes.
    let visual_entities: Vec<_> = p
        .scene
        .entities
        .iter()
        .filter_map(|e| {
            e.components
                .visual
                .as_ref()
                .map(|v| (e.id.as_str(), v, controlled(p, e)))
        })
        .collect();
    let stamped = world::levels::stream::stamped_visuals(p);
    let visual_assets: BTreeMap<_, _> = p
        .assets
        .iter()
        .filter(|(id, a)| {
            matches!(a.format.as_str(), "model" | "actor")
                || (matches!(a.format.as_str(), "glb" | "gltf" | "prototype")
                    && p.scene
                        .entities
                        .iter()
                        .filter_map(|e| e.components.visual.as_ref())
                        .chain(stamped.iter().map(|(_, v)| v))
                        .any(|v| v.uses(id)))
        })
        .map(|(id, a)| (id.as_str(), (&a.format, &a.digest, a.bytes, &a.settings)))
        .collect();
    let mut visuals = sha_json(&(&geom_budget, &visual_entities, &visual_assets))?;
    // Whether baked light still holds depends on far more than the visuals.
    if let Some(light) = crate::baked_light::key(p)? {
        visuals = sha_json(&(&visuals, light))?;
    }

    // 3. Materials: separate cooked `.mat`/`scenery.json` inputs from live
    // MaterialAsset / MaterialInstance / MaterialFunction data stored in world.json.
    let (cooked_materials, materials) = materials_hashes(p)?;

    // 4. Sky: environment.sky + per-level sky + referenced sky asset digests.
    let mut sky_asset_ids = BTreeSet::new();
    if let Some(id) = p
        .game
        .environment
        .sky
        .as_ref()
        .and_then(|s| s.asset.as_deref())
    {
        sky_asset_ids.insert(id);
    }
    let level_skies: BTreeMap<_, _> = level_cfg
        .map(|c| {
            c.scenes
                .iter()
                .map(|(name, level)| {
                    let sky = level.environment.as_ref().and_then(|e| e.sky.as_ref());
                    if let Some(id) = sky.and_then(|s| s.asset.as_deref()) {
                        sky_asset_ids.insert(id);
                    }
                    (name.as_str(), sky)
                })
                .collect()
        })
        .unwrap_or_default();
    let sky_assets: BTreeMap<_, _> = sky_asset_ids
        .into_iter()
        .map(|id| {
            (
                id,
                p.assets.get(id).map(|a| {
                    (
                        &a.format,
                        &a.digest,
                        a.bytes,
                        &a.settings["backgroundWidth"],
                    )
                }),
            )
        })
        .collect();
    let sky = sha_json(&(&p.game.environment.sky, &level_skies, &sky_assets))?;

    // 5. Audio: effective linked config + referenced WAV assets + asset budgets.
    let audio_cfg = crate::audio::linked(p, &crate::audio::effective(p))?;
    let wav_assets: BTreeMap<_, _> = p
        .assets
        .iter()
        .filter(|(id, a)| a.format == "wav" && !crate::assets::users(p, id).is_empty())
        .map(|(id, a)| (id.as_str(), (&a.digest, a.bytes, &a.settings)))
        .collect();
    let audio = sha_json(&(&audio_cfg, &wav_assets, p.budgets().assets))?;

    // 6. Portable UI: p.ui + referenced font/image assets.
    let ui = if p.ui.is_null() {
        String::new()
    } else {
        let mut ui_asset_ids = BTreeSet::new();
        for kind in ["fonts", "images"] {
            if let Some(map) = p.ui[kind].as_object() {
                for v in map.values() {
                    if let Some(id) = v.as_str().filter(|s| *s != "builtin:mono") {
                        ui_asset_ids.insert(id);
                    }
                }
            }
        }
        let ui_assets: BTreeMap<_, _> = ui_asset_ids
            .into_iter()
            .map(|id| {
                (
                    id,
                    p.assets
                        .get(id)
                        .map(|a| (&a.format, &a.digest, a.bytes, &a.settings)),
                )
            })
            .collect();
        sha_json(&(&p.ui, &ui_assets))?
    };

    let planar = p.ui["plane"].is_object();
    // Multi-cell levels.json embeds the list of used audio/<name>.wav names.
    let cell_audio_names: Vec<&str> = if level_cfg.is_some_and(|c| c.cells.is_some()) {
        wav_assets.keys().copied().collect()
    } else {
        Vec::new()
    };
    // Raise the number whenever the cooker writes something else for the same
    // project, or previews keep the old files.
    let cook_key_full = world::fingerprint(&(
        "pe-preview-cook-v6",
        crate::VERSION,
        planar,
        &fixed_scenery,
        &visuals,
        &cooked_materials,
        &sky,
        &cell_audio_names,
    ));
    let cook_key = cook_key_full[..20].to_string();
    let asset_hash = sha_json(&(&cook_key, &audio, &ui))?;

    Ok(ComponentHashes {
        gpu_graph,
        fixed_scenery,
        visuals,
        materials,
        sky,
        audio,
        ui,
        cook_key,
        asset_hash,
    })
}

pub(super) fn fingerprints_json(
    hashes: &ComponentHashes,
    profile: &str,
    world_sha: &str,
    orders_sha: &str,
    width: u32,
    height: u32,
) -> Value {
    json!({
        "profile": profile,
        "gpuGraph": hashes.gpu_graph,
        "fixedScenery": hashes.fixed_scenery,
        "visuals": hashes.visuals,
        "materials": hashes.materials,
        "sky": hashes.sky,
        "world": world_sha,
        "orders": orders_sha,
        "width": width,
        "height": height,
    })
}

pub(super) fn fingerprints_for_sealed(
    db: &Db,
    rev: &str,
    dir: &Path,
) -> Result<(ComponentHashes, String, String)> {
    let p = store::read(&db.sql, rev)?;
    let hashes = component_hashes(&p)?;
    let manifest: Value = project::json_file(project::local(dir, "manifest.json")?)?;
    let world_sha = manifest["files"]["world.json"]["sha256"]
        .as_str()
        .context("missing world.json digest in build manifest")?
        .to_owned();
    let orders_sha = manifest["files"]["orders.psbc"]["sha256"]
        .as_str()
        .context("missing orders.psbc digest in build manifest")?
        .to_owned();
    Ok((hashes, world_sha, orders_sha))
}

/// Resolve an explicit `"stage-<hex>"` build ID back to its revision and verified stage dir.
pub(super) fn locate(
    db: &Db,
    id: &str,
    expected_rev: Option<&str>,
) -> Result<(String, PreparedStage)> {
    ensure!(is_stage_id(id), "invalid preview stage id {id}");
    ensure_tables(&db.sql)?;
    let row: Option<(String, String, String, String, String)> = db
        .sql
        .query_row(
            "select revision, manifest_sha256, world_sha256, orders_sha256, hashes from preview_stages where id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let (revision, expected_seal, world_sha, orders_sha, hashes_raw) =
        row.with_context(|| format!("unknown preview stage {id}"))?;
    if let Some(want) = expected_rev {
        ensure!(
            want == revision,
            "preview stage {id} belongs to revision {revision}, not {want}"
        );
    }
    let dir = project::local(&db.root, &format!(".engine/preview-stages/{id}"))?;
    let manifest_path = project::local(&dir, "manifest.json")?;
    ensure!(
        manifest_path.is_file() && leads(&dir),
        "preview stage {id} is no longer on disk; omit build to re-stage"
    );
    let manifest_bytes = fs::read(&manifest_path)?;
    let seal = pack::sha(&manifest_bytes);
    ensure!(
        seal == expected_seal,
        "preview stage {id} manifest differs from stored digest"
    );
    let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
    ensure!(
        manifest["schema"] == SCHEMA
            && manifest["kind"] == "native-preview"
            && manifest["build"] == id,
        "invalid native preview stage manifest for {id}"
    );
    ensure!(
        fs::read(dir.join("orders.psbc")).is_ok_and(|code| !world::from_other_engine(&code)),
        "preview stage {id} was made with another version of the engine; omit build to re-stage"
    );
    // The folder of the pages belongs to nobody alone, so somebody may have emptied it.
    ensure!(
        whole(&dir, manifest_files(&manifest).filter(|file| file.2)),
        "preview stage {id} has lost pages of its geometry; omit build to re-stage"
    );
    let hashes: ComponentHashes = serde_json::from_str(&hashes_raw)?;
    touch_mtime(&manifest_path);
    Ok((
        revision,
        PreparedStage {
            id: id.to_owned(),
            dir,
            seal,
            world_sha,
            orders_sha,
            hashes,
            cooked: false,
            exact_hit: true,
        },
    ))
}

fn verify_cook_cache(cook_dir: &Path) -> Result<Option<BTreeMap<String, CachedFile>>> {
    let index_path = cook_dir.join(COOK_INDEX);
    if !index_path.is_file() {
        return Ok(None);
    }
    let files: BTreeMap<String, CachedFile> = match project::json_file(&index_path) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if !whole(cook_dir, files.iter().map(|(rel, meta)| (rel.as_str(), meta.bytes, meta.shared))) {
        return Ok(None);
    }
    touch_mtime(&index_path);
    Ok(Some(files))
}

fn ensure_cook_cache(
    p: &Project,
    root: &Path,
    cache_root: &Path,
    cook_key: &str,
) -> Result<(PathBuf, BTreeMap<String, CachedFile>, bool)> {
    let cook_name = format!("cook-{cook_key}");
    let cook_dir = cache_root.join(&cook_name);
    if let Some(files) = verify_cook_cache(&cook_dir)? {
        return Ok((cook_dir, files, false));
    }
    if cook_dir.exists() && !discard(&cook_dir) {
        let _ = fs::remove_dir_all(&cook_dir);
    }
    let tmp = unique_temp(cache_root, "cook")?;
    let share = Share { pages: Pages::beside(cache_root), dir: &tmp.0, files: Default::default() };
    crate::levels::cook(p, root, &tmp.0, Some(&share))?;
    let mut files = share.files.into_inner().expect("pages of a cook");
    walk_files(&tmp.0, &tmp.0, &mut files)?;
    project::atomic(tmp.0.join(COOK_INDEX), serde_json::to_vec(&files)?)?;
    install_dir(tmp, &cook_dir, COOK_INDEX)?;
    let files = verify_cook_cache(&cook_dir)?
        .context("cooked preview cache entry vanished immediately after install")?;
    Ok((cook_dir, files, true))
}

fn ensure_ui_cache(
    p: &Project,
    root: &Path,
    cache_root: &Path,
    ui_hash: &str,
) -> Result<Option<(PathBuf, CachedFile, String)>> {
    if p.ui.is_null() {
        return Ok(None);
    }
    crate::ui::validate(p)?;
    let ui_name = format!("ui-{}", &ui_hash[..20]);
    let ui_dir = cache_root.join(&ui_name);
    let meta_path = ui_dir.join(UI_META);
    let pui_path = ui_dir.join("interface.pui");
    if meta_path.is_file()
        && pui_path.is_file()
        && let Ok(meta) = project::json_file::<CachedFile>(&meta_path)
        && fs::metadata(&pui_path).is_ok_and(|m| m.is_file() && m.len() == meta.bytes)
    {
        touch_mtime(&meta_path);
        return Ok(Some((pui_path, meta, ui_name)));
    }
    if ui_dir.exists() {
        let _ = fs::remove_dir_all(&ui_dir);
    }
    let packed = crate::ui::cook(p, root)?;
    let meta = CachedFile {
        bytes: packed.len() as u64,
        sha256: pack::sha(&packed),
        shared: false,
    };
    let tmp = unique_temp(cache_root, "ui")?;
    project::atomic(tmp.0.join("interface.pui"), &packed)?;
    project::atomic(tmp.0.join(UI_META), serde_json::to_vec(&meta)?)?;
    install_dir(tmp, &ui_dir, UI_META)?;
    Ok(Some((ui_dir.join("interface.pui"), meta, ui_name)))
}

fn ensure_audio_cache(
    p: &Project,
    root: &Path,
    cache_root: &Path,
    audio_hash: &str,
) -> Result<(CachedAudio, String)> {
    let audio_name = format!("audio-{}.json", &audio_hash[..20]);
    let cache_path = cache_root.join(&audio_name);
    if cache_path.is_file()
        && let Ok(cached) = project::json_file::<CachedAudio>(&cache_path)
    {
        let intact = cached.files.iter().all(|(rel, meta)| {
            let Some(name) = rel
                .strip_prefix("audio/")
                .and_then(|s| s.strip_suffix(".wav"))
            else {
                return false;
            };
            p.assets.get(name).is_some_and(|asset| {
                asset.digest == meta.digest
                    && crate::assets::path(root, asset)
                        .and_then(|path| Ok(fs::metadata(path)?))
                        .is_ok_and(|m| m.is_file() && m.len() == meta.bytes)
            })
        });
        if intact {
            touch_mtime(&cache_path);
            return Ok((cached, audio_name));
        }
    }
    let audio_cfg = crate::audio::linked(p, &crate::audio::effective(p))?;
    let mut wav_bytes = BTreeMap::new();
    let mut files = BTreeMap::new();
    for (name, asset) in &p.assets {
        if asset.format != "wav" || crate::assets::users(p, name).is_empty() {
            continue;
        }
        let data = crate::assets::bytes(root, asset)?;
        let rel = format!("audio/{name}.wav");
        files.insert(
            rel.clone(),
            CachedAudioFile {
                bytes: data.len() as u64,
                sha256: pack::sha(&data),
                digest: asset.digest.clone(),
            },
        );
        wav_bytes.insert(rel, data);
    }
    let report = crate::audio::preflight_with_budget(&audio_cfg, &wav_bytes, p.budgets().assets)?;
    let cached = CachedAudio {
        audio_limits: report["limits"].clone(),
        files,
    };
    project::atomic(&cache_path, serde_json::to_vec(&cached)?)?;
    Ok((cached, audio_name))
}

fn entry_mtime(path: &Path) -> SystemTime {
    for marker in ["manifest.json", COOK_INDEX, UI_META] {
        let p = path.join(marker);
        if let Ok(m) = fs::metadata(&p)
            && let Ok(t) = m.modified()
        {
            return t;
        }
    }
    fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Bytes of a file, or of all files in a folder. The sizes come with the list of
/// a folder. Windows takes a hundred times longer to open every file for its own.
/// A folder that several others lead to counts for the first one, see `link_all`.
fn weight(path: &Path, meta: std::io::Result<fs::Metadata>, led: &mut BTreeSet<PathBuf>) -> u64 {
    match meta {
        Ok(meta) if meta.is_symlink() => match fs::read_link(path) {
            Ok(to) if led.insert(to.clone()) => weight(&to, fs::symlink_metadata(&to), led),
            _ => 0,
        },
        Ok(meta) if meta.is_dir() => fs::read_dir(path)
            .map_or(0, |items| items.flatten().map(|item| weight(&item.path(), item.metadata(), led)).sum()),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

/// Remove the oldest entries of a cache folder until at most `max_keep` are left, and until
/// they fit in `max_bytes`. Of entries with one time, the last by name go first.
pub fn prune_dir(dir: &Path, max_keep: usize, max_bytes: u64, keep_names: &[&str]) -> Result<Vec<String>> {
    prune_with(dir, max_keep, max_bytes, keep_names, |_| 0)
}
/// `more` says how many bytes an entry needs elsewhere.
fn prune_with(dir: &Path, max_keep: usize, max_bytes: u64, keep_names: &[&str], mut more: impl FnMut(&Path) -> u64) -> Result<Vec<String>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    sweep(dir);
    let mut entries = Vec::new();
    let (mut protected, mut total) = (0usize, 0);
    let mut led = BTreeSet::new();
    let mut size = |path: &Path| if max_bytes == u64::MAX { 0 } else { weight(path, fs::symlink_metadata(path), &mut led) + more(path) };
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if keep_names.contains(&name.as_str()) {
            protected += 1;
            total += size(&item.path());
            continue;
        }
        let path = item.path();
        entries.push((entry_mtime(&path), name, path));
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let keep_other = max_keep.saturating_sub(protected);
    let mut removed = Vec::new();
    for (i, (_, name, path)) in entries.into_iter().enumerate() {
        if i < keep_other && total <= max_bytes {
            total = total.saturating_add(size(&path));
            if total <= max_bytes {
                continue;
            }
        }
        if discard(&path) {
            removed.push(name);
        }
    }
    Ok(removed)
}

fn record_state(
    db: &Db,
    s: &Session,
    rev: &str,
    stage: &PreparedStage,
) -> Result<()> {
    let now = store::now();
    let hashes_json = serde_json::to_string(&stage.hashes)?;
    let tx = store::transaction(&db.sql)?;
    tx.execute(
        "insert or replace into preview_stages(id, revision, manifest_sha256, world_sha256, orders_sha256, hashes, created) values(?,?,?,?,?,?,?)",
        params![
            stage.id,
            rev,
            stage.seal,
            stage.world_sha,
            stage.orders_sha,
            hashes_json,
            now
        ],
    )?;
    tx.execute(
        "insert or replace into preview_stage_state(session, revision, stage_id, cook_key, asset_hash, gpu_graph_key, scenery_key, materials_key, visuals_key, sky_key, audio_key, ui_key, updated) values(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            s.id,
            rev,
            stage.id,
            stage.hashes.cook_key,
            stage.hashes.asset_hash,
            stage.hashes.gpu_graph,
            stage.hashes.fixed_scenery,
            stage.hashes.materials,
            stage.hashes.visuals,
            stage.hashes.sky,
            stage.hashes.audio,
            stage.hashes.ui,
            now
        ],
    )?;
    tx.commit()?;
    Ok(())
}

/// Prepare (or reuse from cache) a `schema: 1`, `kind: "native-preview"` stage
/// for `rev` without touching any web build artifacts or queues.
pub(super) fn prepare(db: &Db, s: &Session, rev: &str) -> Result<PreparedStage> {
    ensure_tables(&db.sql)?;

    // Fast exact-hit check via session state when the same immutable revision
    // is previewed again (e.g., different camera, tick, resolution, or candidate).
    let prev: Option<(String, String)> = db
        .sql
        .query_row(
            "select revision, stage_id from preview_stage_state where session=?",
            [&s.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((prev_rev, prev_stage_id)) = prev
        && prev_rev == rev
        && let Ok((_, stage)) = locate(db, &prev_stage_id, Some(rev))
    {
        // Confirm engine version still matches before returning exact hit.
        if let Ok(manifest) =
            project::json_file::<Value>(stage.dir.join("manifest.json"))
            && manifest["version"] == crate::VERSION
            && manifest.get("presentation").is_some()
        {
            return Ok(stage);
        }
    }

    let p = store::read(&db.sql, rev)?;
    let prepared = prepare_world(db, &p, &db.root, STAGES)?;
    record_state(db, s, rev, &prepared)?;
    Ok(prepared)
}

const STAGES: &str = "preview-stages";
/// Stages of worlds that are no revision, so they never push out one that is.
pub(super) const LOOSE: &str = "preview-looks";

/// The stage for a world, whether or not a revision holds it. `home` is the
/// folder its assets are stored under. The caches are those of the project.
pub(super) fn prepare_world(db: &Db, p: &Project, home: &Path, stages: &str) -> Result<PreparedStage> {
    crate::assets::validate(p)?;
    let hashes = component_hashes(p)?;
    let orders_bytes = project::compile(p)?;
    let orders_sha = pack::sha(&orders_bytes);
    let stripped = project::strip_world(p, home)?;
    let world_bytes = serde_json::to_vec(&stripped)?;
    let world_sha = pack::sha(&world_bytes);
    let planar = p.ui["plane"].is_object();

    let stage_hex = &world::fingerprint(&(
        "pe-preview-stage-v3",
        crate::VERSION,
        &p.game.id,
        planar,
        &hashes.cook_key,
        &hashes.audio,
        &hashes.ui,
        &world_sha,
        &orders_sha,
    ))[..20];
    let stage_id = format!("stage-{stage_hex}");

    let stages_root = project::local(&db.root, &format!(".engine/{stages}"))?;
    let cache_root = project::local(&db.root, ".engine/preview-cache")?;
    store::private_dir(&stages_root)?;
    store::private_dir(&cache_root)?;

    let stage_dir = stages_root.join(&stage_id);
    let manifest_path = stage_dir.join("manifest.json");
    if manifest_path.is_file()
        && let Ok(manifest_bytes) = fs::read(&manifest_path)
        && let Ok(manifest) = serde_json::from_slice::<Value>(&manifest_bytes)
        && manifest["schema"] == SCHEMA
        && manifest["kind"] == "native-preview"
        && manifest["build"] == stage_id
        && manifest["version"] == crate::VERSION
        && manifest["files"]["world.json"]["sha256"] == world_sha
        && manifest["files"]["orders.psbc"]["sha256"] == orders_sha
    {
        if leads(&stage_dir) && whole(&stage_dir, manifest_files(&manifest)) {
            touch_mtime(&manifest_path);
            let prepared = PreparedStage {
                id: stage_id,
                dir: stage_dir,
                seal: pack::sha(&manifest_bytes),
                world_sha,
                orders_sha,
                hashes,
                cooked: false,
                exact_hit: true,
            };
            return Ok(prepared);
        }
        if !discard(&stage_dir) {
            let _ = fs::remove_dir_all(&stage_dir);
        }
    }

    // Cook cache lookup (skips levels::cook completely on script/lighting/camera/env-only edits!).
    let (cook_dir, cook_files, cooked) =
        ensure_cook_cache(p, home, &cache_root, &hashes.cook_key)?;
    let ui_cached = ensure_ui_cache(p, home, &cache_root, &hashes.ui)?;
    let (audio_cached, audio_cache_name) =
        ensure_audio_cache(p, home, &cache_root, &hashes.audio)?;

    // Assemble stage directory atomically via hardlinks + fresh world.json / orders.psbc.
    let tmp_stage = unique_temp(&stages_root, "stage")?;
    let mut manifest_files = BTreeMap::<String, Value>::new();

    link_all(&cook_dir, &cook_files, &tmp_stage.0)?;
    for (rel, meta) in &cook_files {
        let mut item = json!({
            "path": rel,
            "bytes": meta.bytes,
            "sha256": meta.sha256,
        });
        if meta.shared {
            item["shared"] = json!(true);
        }
        manifest_files.insert(rel.clone(), item);
    }

    if let Some((ref pui_src, ref meta, _)) = ui_cached {
        let dst = tmp_stage.0.join("interface.pui");
        link_or_copy(pui_src, &dst)?;
        manifest_files.insert(
            "interface.pui".into(),
            json!({
                "path": "interface.pui",
                "bytes": meta.bytes,
                "sha256": meta.sha256,
            }),
        );
    }

    for (rel, meta) in &audio_cached.files {
        let name = rel
            .strip_prefix("audio/")
            .and_then(|s| s.strip_suffix(".wav"))
            .context("invalid audio stage path")?;
        let asset = p.assets.get(name).context("missing referenced audio asset")?;
        let src = crate::assets::path(home, asset)?;
        let dst = tmp_stage.0.join(rel);
        link_or_copy(&src, &dst)?;
        manifest_files.insert(
            rel.clone(),
            json!({
                "path": rel,
                "bytes": meta.bytes,
                "sha256": meta.sha256,
            }),
        );
    }

    if world::levels::stream::cooked::budget(p) > 0
        && let Some(nav_bytes) =
            world::levels::stream::cooked::bake(&stripped).map_err(anyhow::Error::msg)?
    {
        let nav_name = world::levels::stream::cooked::FILE;
        project::atomic(tmp_stage.0.join(nav_name), &nav_bytes)?;
        manifest_files.insert(
            nav_name.into(),
            json!({
                "path": nav_name,
                "bytes": nav_bytes.len(),
                "sha256": pack::sha(&nav_bytes),
            }),
        );
    }

    project::atomic(tmp_stage.0.join("world.json"), &world_bytes)?;
    manifest_files.insert(
        "world.json".into(),
        json!({
            "path": "world.json",
            "bytes": world_bytes.len(),
            "sha256": world_sha,
        }),
    );

    project::atomic(tmp_stage.0.join("orders.psbc"), &orders_bytes)?;
    manifest_files.insert(
        "orders.psbc".into(),
        json!({
            "path": "orders.psbc",
            "bytes": orders_bytes.len(),
            "sha256": orders_sha,
        }),
    );

    let manifest = json!({
        "schema": SCHEMA,
        // Beside the folder of the stages, for the files that are shared.
        "pages": pages::FOLDER,
        "kind": "native-preview",
        "build": stage_id,
        "project": p.game.id,
        "version": crate::VERSION,
        "renderer": if planar { "planar" } else { "spatial" },
        "audioLimits": audio_cached.audio_limits,
        "presentation": p.ui["presentation"],
        "files": manifest_files,
    });
    let manifest_bytes = serde_json::to_vec(&manifest)?;
    let seal = pack::sha(&manifest_bytes);
    project::atomic(tmp_stage.0.join("manifest.json"), &manifest_bytes)?;
    install_dir(tmp_stage, &stage_dir, "manifest.json")?;

    let prepared = PreparedStage {
        id: stage_id.clone(),
        dir: stage_dir,
        seal,
        world_sha,
        orders_sha,
        hashes,
        cooked,
        exact_hit: false,
    };

    let cook_cache_name = format!("cook-{}", prepared.hashes.cook_key);
    let mut keep_cache = vec![cook_cache_name.as_str(), audio_cache_name.as_str()];
    if let Some((_, _, ref ui_cache_name)) = ui_cached {
        keep_cache.push(ui_cache_name.as_str());
    }
    prune(db, &stages_root, &cache_root, &stage_id, &keep_cache);
    if cooked {
        Pages::beside(&cache_root).prune(|| listed_pages(&cache_root));
    }
    Ok(prepared)
}
/// The shared pages that a stage or a cook lists, with their sizes. `None` for a list that can't be read.
fn pages_of(entry: &Path) -> Option<Vec<(String, u64)>> {
    #[derive(Deserialize)]
    struct Item { bytes: u64, #[serde(default)] shared: bool }
    #[derive(Deserialize)]
    struct Manifest { files: BTreeMap<String, Item> }
    let read = |name: &str| match fs::read(entry.join(name)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(None),
        data => data.ok().map(Some),
    };
    let files = match (read("manifest.json")?, read(COOK_INDEX)?) {
        (Some(data), _) => serde_json::from_slice::<Manifest>(&data).ok()?.files,
        (None, Some(data)) => serde_json::from_slice(&data).ok()?,
        (None, None) => return Some(vec![]),
    };
    Some(files.into_iter().filter(|(_, item)| item.shared).filter_map(|(file, item)| Some((Pages::name(&file)?.to_owned(), item.bytes))).collect())
}
/// The names of all pages that a cook or a stage of the project needs.
fn listed_pages(caches: &Path) -> Option<HashSet<String>> {
    let folders = [caches.to_owned(), caches.with_file_name(STAGES), caches.with_file_name(LOOSE)];
    let entries = folders.iter().filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()).collect::<Vec<_>>();
    let lists = pack::each(&entries, |entry| pages_of(entry).context("unreadable list")).ok()?;
    Some(lists.into_iter().flatten().map(|(name, _)| name).collect())
}
/// Keep the latest stages and what they were made from, as far as they fit. A cook stays
/// while a stage leads to it, which another session may still show.
fn prune(db: &Db, stages: &Path, caches: &Path, stage: &str, keep: &[&str]) {
    // A page counts for the first entry that needs it.
    let counted = || {
        let mut seen = HashSet::new();
        move |entry: &Path| pages_of(entry).into_iter().flatten().filter(|(name, _)| seen.insert(name.clone())).map(|(_, bytes)| bytes).sum::<u64>()
    };
    if let Ok(pruned) = prune_with(stages, MAX_STAGES, MOST_BYTES, &[stage], counted()) {
        for old in pruned {
            let _ = db
                .sql
                .execute("delete from preview_stages where id=?", [&old]);
        }
    }
    let used = cooks_in_use(caches);
    let keep = keep.iter().copied().chain(used.iter().map(String::as_str)).collect::<Vec<_>>();
    let _ = prune_with(caches, MAX_CACHE_ENTRIES, MOST_BYTES, &keep, counted());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assets, materials, surfaces};
    use ::image::{Rgba, RgbaImage};
    use world::materials::ParamValue;

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn empty(tag: &str) -> Result<Self> {
            let id = store::token(&rusqlite::Connection::open_in_memory()?, tag)?;
            let dir = std::env::temp_dir().join(id);
            fs::create_dir(&dir)?;
            Ok(Self(dir))
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_pruned_cache_keeps_the_newest_files_that_fit() -> Result<()> {
        let temp = TempDirGuard::empty("prune")?;
        let now = SystemTime::now();
        let old = now - std::time::Duration::from_secs(60);
        for (name, bytes, time) in [("a", 10, old), ("b", 10, now), ("c", 10, now), ("d", 10, now)] {
            fs::write(temp.0.join(name), vec![0; bytes])?;
            fs::File::options().write(true).open(temp.0.join(name))?.set_modified(time)?;
        }
        assert!(prune_dir(&temp.0, 4, 40, &[])?.is_empty());
        // The old file goes first, then the last of those with one time.
        assert_eq!(prune_dir(&temp.0, 4, 39, &[])?, ["a"]);
        assert_eq!(prune_dir(&temp.0, 4, 20, &[])?, ["d"]);
        assert_eq!(prune_dir(&temp.0, 1, 20, &[])?, ["c"]);
        // A folder weighs what is in it, and one that has to stay counts too.
        fs::create_dir_all(temp.0.join("cook/deep"))?;
        fs::write(temp.0.join("cook/deep/file"), [0; 25])?;
        assert!(prune_dir(&temp.0, 4, 35, &["cook"])?.is_empty());
        assert_eq!(prune_dir(&temp.0, 4, 34, &["cook"])?, ["b"]);
        assert_eq!(prune_dir(&temp.0, 4, 24, &[])?, ["cook"]);
        Ok(())
    }

    fn open_session(db: &Db) -> Result<Session> {
        let grants = ["read", "stage", "commit", "execute"].map(String::from);
        let opened = db.new_session("ada", &json!({"branch":"main","key":"open/main"}), &grants)?;
        db.session("ada", opened.text("session")?)
    }

    /// Every file that the manifest of a stage names, as the player reads it.
    fn files_of(stage: &PreparedStage) -> Result<BTreeMap<String, String>> {
        let manifest: Value = project::json_file(stage.dir.join("manifest.json"))?;
        let files = manifest["files"].as_object().context("files")?;
        files.iter().map(|(name, item)| {
            let data = stage.read(name)?;
            assert_eq!((item["sha256"].as_str(), item["bytes"].as_u64()), (Some(pack::sha(&data).as_str()), Some(data.len() as u64)), "{name}");
            Ok((name.clone(), pack::sha(&data)))
        }).collect()
    }

    #[test]
    fn a_stage_and_its_cook_go_without_leaving_half_of_each_other() -> Result<()> {
        let tmp = TempDirGuard::empty("stage_and_cook")?;
        let p = project::template("blank")?;
        project::write(&tmp.0, &p)?;
        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;
        let first = prepare(&db, &s, &s.head)?;
        let files = files_of(&first)?;
        assert_eq!(cook_of(&first.dir).is_some(), cfg!(windows));
        let caches = tmp.0.join(".engine/preview-cache");
        let cook = caches.join(format!("cook-{}", first.hashes.cook_key));

        // A stage goes and its cook stays whole.
        assert!(discard(&first.dir) && !first.dir.exists());
        assert!(verify_cook_cache(&cook)?.is_some());
        let again = prepare(&db, &s, &s.head)?;
        assert!(!again.cooked && !again.exact_hit);
        assert_eq!(files_of(&again)?, files);

        // A stage that another session shows keeps its cook, however old both are.
        let stages = tmp.0.join(".engine/preview-stages");
        let looks = prepare_world(&db, &p, &tmp.0, LOOSE)?;
        assert_eq!((looks.cooked, &files_of(&looks)?), (false, &files));
        for i in 0..2 * MAX_CACHE_ENTRIES {
            let newer = caches.join(format!("cook-{i}"));
            fs::create_dir(&newer)?;
            fs::write(newer.join(COOK_INDEX), b"{}")?;
        }
        assert!(discard(&again.dir));
        assert!(weight(&looks.dir, fs::symlink_metadata(&looks.dir), &mut BTreeSet::new()) > fs::metadata(cook.join("scenery/foundation.mesh"))?.len());
        prune(&db, &stages, &caches, "", &[]);
        assert_eq!(fs::read_dir(&caches)?.count(), MAX_CACHE_ENTRIES);
        assert_eq!(cook.is_dir(), cfg!(windows));
        assert_eq!(files_of(&looks)?, files);
        let again = prepare(&db, &s, &s.head)?;

        // The cook goes all the same, or the whole cache by hand. The stage is made anew.
        for by_hand in [false, true] {
            if by_hand {
                fs::remove_dir_all(&caches)?;
            } else {
                assert!(discard(&cook) || !cfg!(windows));
            }
            assert_eq!(locate(&db, &again.id, None).is_err(), cfg!(windows));
            let anew = prepare(&db, &s, &s.head)?;
            assert_eq!((anew.cooked, &anew.id), (cfg!(windows), &again.id));
            assert_eq!(files_of(&anew)?, files);
        }

        // A page that is cut short is noticed as well.
        if cfg!(windows) {
            fs::write(cook.join("scenery/foundation.mesh"), b"cut")?;
            db.sql.execute("delete from preview_stage_state", [])?;
            let anew = prepare(&db, &s, &s.head)?;
            assert!(anew.cooked);
            assert_eq!(files_of(&anew)?, files);
        }

        // What a process that was stopped had begun to remove goes with the next cleaning.
        fs::create_dir_all(caches.join(format!("{OLD}cook-1")))?;
        fs::create_dir(caches.join(".tmp-cook-of-another"))?;
        prune_dir(&caches, MAX_CACHE_ENTRIES, MOST_BYTES, &[])?;
        assert!(!caches.join(format!("{OLD}cook-1")).exists() && caches.join(".tmp-cook-of-another").exists());
        Ok(())
    }

    /// Every file below a folder that isn't a link, with its size.
    #[cfg(windows)]
    fn sizes(dir: &Path) -> Result<BTreeMap<PathBuf, u64>> {
        let mut out = BTreeMap::new();
        for item in fs::read_dir(dir)? {
            let item = item?;
            if item.file_type()?.is_dir() {
                out.extend(sizes(&item.path())?);
            } else if item.file_type()?.is_file() {
                out.insert(item.path(), item.metadata()?.len());
            }
        }
        Ok(out)
    }

    #[cfg(windows)]
    #[test]
    fn links_of_a_stage_survive_a_move_a_copy_and_a_disk_without_them() -> Result<()> {
        let tmp = TempDirGuard::empty("stage_links")?;
        let p = project::template("blank")?;
        let show = |root: &Path| -> Result<PreparedStage> {
            let db = Db::open(root, "ada")?;
            let s = open_session(&db)?;
            prepare(&db, &s, &s.head)
        };
        let [first, moved, copied] = ["first", "moved", "copied"].map(|n| tmp.0.join(n));
        fs::create_dir(&first)?;
        project::write(&first, &p)?;
        let stage = show(&first)?;
        let files = files_of(&stage)?;
        assert!(show(&first)?.exact_hit);

        // In a project that was moved, the links lead nowhere.
        fs::rename(&first, &moved)?;
        let stage = show(&moved)?;
        assert!(!stage.exact_hit && !stage.cooked);
        assert_eq!(files_of(&stage)?, files);
        assert!(show(&moved)?.exact_hit);

        // A copy whose links still lead to the original gets its own.
        fn copy(from: &Path, to: &Path) -> Result<()> {
            fs::create_dir(to)?;
            for item in fs::read_dir(from)? {
                let item = item?;
                let (at, kind) = (to.join(item.file_name()), item.file_type()?);
                if kind.is_symlink() {
                    crate::junction::make(&fs::read_link(item.path())?, &at)?;
                } else if kind.is_dir() {
                    copy(&item.path(), &at)?;
                } else {
                    fs::copy(item.path(), &at)?;
                }
            }
            Ok(())
        }
        copy(&moved, &copied)?;
        let cooks = moved.join(".engine/preview-cache");
        let before = sizes(&cooks)?;
        let stage = show(&copied)?;
        assert!(!stage.exact_hit && !stage.cooked);
        assert_eq!(files_of(&stage)?, files);

        // However a stage goes, the cook that it leads to keeps every file.
        let cook = cook_of(&stage.dir).context("no link")?;
        assert!(cook.starts_with(copied.canonicalize()?) || cook.starts_with(&copied), "{cook:?}");
        let ours = sizes(&cook)?;
        assert!(discard(&stage.dir) && sizes(&cook)? == ours);
        let stage = show(&copied)?;
        fs::remove_dir_all(&stage.dir)?;
        assert_eq!(sizes(&cook)?, ours);
        let stage = show(&copied)?;
        fs::rename(&stage.dir, stage.dir.with_file_name(format!("{OLD}{}", stage.id)))?;
        prune_dir(&copied.join(".engine/preview-stages"), 0, 0, &[])?;
        assert_eq!((stage.dir.parent().context("parent")?.read_dir()?.count(), sizes(&cook)?), (0, ours));
        assert_eq!(sizes(&cooks)?, before);

        // Where no link can be made, here because the folder is there already, the files get
        // names of their own. That is also what happens on a network drive.
        let whole = verify_cook_cache(&cook)?.context("no cook")?;
        let plain = tmp.0.join("plain");
        for folder in whole.keys().filter_map(|rel| Some(rel.split_once('/')?.0)).collect::<BTreeSet<_>>() {
            fs::create_dir_all(plain.join(folder))?;
        }
        link_all(&cook, &whole, &plain)?;
        assert!(cook_of(&plain).is_none() && sizes(&plain)?.len() == whole.len());
        fs::remove_dir_all(&plain)?;
        assert!(verify_cook_cache(&cook)?.is_some());
        Ok(())
    }

    fn add_surface_asset(root: &Path, p: &mut Project, id: &str, slot: u32, rgba: [u8; 4]) -> Result<()> {
        let maps = surfaces::Maps {
            color: Some(RgbaImage::from_pixel(16, 16, Rgba(rgba))),
            ..Default::default()
        };
        let bytes = maps.encode(slot, art::material::MODEL, &json!({}))?;
        let digest = world::digest(&bytes);
        assets::persist(root, &digest, &bytes)?;
        p.assets.insert(
            id.into(),
            world::Asset {
                digest: digest.clone(),
                format: "surface".into(),
                source: assets::source_name(&digest, "surface"),
                license: "MIT".into(),
                author: "test".into(),
                distribute: true,
                bytes: bytes.len(),
                settings: json!({"slot": slot, "flags": art::material::MODEL}),
            },
        );
        Ok(())
    }

    #[test]
    fn only_referenced_gas_sources_and_their_bindings_change_the_cook() -> Result<()> {
        let mut p = project::template("blank")?;
        p.scene.entities.clear();
        let initial = component_hashes(&p)?;
        for id in ["smoke", "steam"] {
            let digest = world::digest(id.as_bytes());
            p.assets.insert(id.into(), world::Asset {
                source: assets::source_name(&digest, "volume"),
                digest, format: "volume".into(), bytes: id.len(), license: "MIT".into(),
                author: "fixture".into(), distribute: true, settings: json!({}),
            });
        }
        assert_eq!(component_hashes(&p)?.cook_key, initial.cook_key);
        for (index, asset) in ["smoke", "steam"].into_iter().enumerate() {
            p.scene.entities.push(world::Entity {
                id: format!("emitter{index}"), name: "gas".into(), parent: None, tags: vec![],
                components: world::Components {
                    gas: Some(serde_json::from_value(json!({"asset": asset}))?),
                    ..Default::default()
                },
            });
        }
        assets::validate(&p)?;
        assert_eq!(assets::users(&p, "smoke"), ["emitter0"]);
        let first = component_hashes(&p)?;
        p.scene.entities[0].components.gas.as_mut().unwrap().asset = "steam".into();
        p.scene.entities[1].components.gas.as_mut().unwrap().asset = "smoke".into();
        let swapped = component_hashes(&p)?;
        assert_ne!(first.fixed_scenery, swapped.fixed_scenery);
        assert_ne!(first.cook_key, swapped.cook_key);
        let asset = p.assets.get_mut("steam").unwrap();
        asset.digest = world::digest(b"other");
        asset.source = assets::source_name(&asset.digest, "volume");
        assert_ne!(swapped.cook_key, component_hashes(&p)?.cook_key);
        p.assets.remove("steam");
        assert!(assets::validate(&p).is_err());
        Ok(())
    }

    #[test]
    fn material_instance_edit_skips_cook_and_updates_materials_hash() -> Result<()> {
        let mut p = project::template("blank")?;
        let tmp = TempDirGuard::empty("stage_mat_zero_cook")?;
        add_surface_asset(&tmp.0, &mut p, "stone_tex", 0, [160, 145, 130, 255])?;
        materials::edit(
            &mut p,
            "material.set",
            &json!({
                "id": "weathered_bronze",
                "material": {
                    "baseSurface": "stone_tex",
                    "roughness": 0.4,
                    "metallic": 0.9,
                    "params": {
                        "patina_amount": {"kind": "scalar", "default": 0.35, "min": 0.0, "max": 1.0},
                        "patina_color": {"kind": "color", "default": "#3d7a68"}
                    },
                    "surface": "var o = oe_surface(p);\no.base = mix(o.base, params.patina_color, params.patina_amount);\nreturn o;"
                }
            }),
        )?;
        materials::edit(
            &mut p,
            "material.instance",
            &json!({
                "id": "aged_bronze",
                "instance": {
                    "parent": "weathered_bronze",
                    "roughness": 0.55,
                    "params": { "patina_amount": 0.7 }
                }
            }),
        )?;
        p.scene.entities.push(world::Entity {
            id: "plinth".into(),
            name: "Plinth".into(),
            parent: None,
            tags: vec![],
            components: world::Components {
                transform: world::Transform::at(0.0, 0.5, 0.0),
                visual: Some(world::Visual {
                    kind: "box".into(),
                    material: Some("aged_bronze".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        });
        project::write(&tmp.0, &p)?;

        let db = Db::open(&tmp.0, "ada")?;
        let s = open_session(&db)?;

        let first = prepare(&db, &s, &s.head)?;
        assert!(first.cooked, "initial stage must cook scenery and surfaces");
        assert!(!first.exact_hit);

        // 1. Tweaking a MaterialInstance parameter and scalar override must NOT recook!
        let edit_inst = db.edit(
            &s,
            "material.instance",
            &json!({"base": s.head, "key": "tweak-inst-param"}),
            |proj| {
                let inst = proj.material_instances.get_mut("aged_bronze").unwrap();
                inst.roughness = Some(0.85);
                inst.params
                    .insert("patina_amount".into(), ParamValue::Scalar(0.25));
                Ok(json!({}))
            },
        )?;
        let rev_inst = edit_inst.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let second = prepare(&db, &s, &rev_inst)?;

        assert!(
            !second.cooked,
            "tweaking MaterialInstance params must skip levels::cook (zero mesh/texture recook)"
        );
        assert!(!second.exact_hit);
        assert_eq!(second.hashes.cook_key, first.hashes.cook_key);
        assert_ne!(
            second.hashes.materials, first.hashes.materials,
            "hashes.materials must change so preview worker classifies ReloadTier::Materials"
        );
        assert_ne!(second.world_sha, first.world_sha);
        assert_eq!(second.orders_sha, first.orders_sha);
        assert_eq!(second.hashes.fixed_scenery, first.hashes.fixed_scenery);
        assert_eq!(second.hashes.visuals, first.hashes.visuals);
        assert_eq!(second.hashes.sky, first.hashes.sky);
        assert_eq!(second.hashes.gpu_graph, first.hashes.gpu_graph);

        let cooked_world: Project = project::cooked_world(&second.dir)?;
        assert_eq!(
            cooked_world.material_instances["aged_bronze"].params["patina_amount"],
            ParamValue::Scalar(0.25)
        );
        assert_eq!(
            cooked_world.material_instances["aged_bronze"].roughness,
            Some(0.85)
        );

        // 2. Editing a MaterialAsset WGSL surface body (without changing surface asset refs)
        // also skips mesh/texture recook while invalidating hashes.materials.
        let edit_wgsl = db.edit(
            &s,
            "material.set",
            &json!({"base": rev_inst, "key": "tweak-master-wgsl"}),
            |proj| {
                let mat = proj.materials.get_mut("weathered_bronze").unwrap();
                mat.surface = Some(
                    "var o = oe_surface(p);\no.base = mix(o.base, params.patina_color, params.patina_amount * 0.5);\nreturn o;"
                        .into(),
                );
                Ok(json!({}))
            },
        )?;
        let rev_wgsl = edit_wgsl.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let third = prepare(&db, &s, &rev_wgsl)?;
        assert!(!third.cooked, "WGSL edit must not recook meshes or .mat files");
        assert_eq!(third.hashes.cook_key, first.hashes.cook_key);
        assert_ne!(third.hashes.materials, second.hashes.materials);
        assert_ne!(third.world_sha, second.world_sha);
        assert_eq!(third.hashes.fixed_scenery, first.hashes.fixed_scenery);
        assert_eq!(third.hashes.visuals, first.hashes.visuals);
        assert_eq!(third.hashes.sky, first.hashes.sky);
        assert_eq!(third.hashes.gpu_graph, first.hashes.gpu_graph);

        // 3. Adding and referencing a new surface asset MUST invalidate cook_key and recook.
        let edit_surf = db.edit(
            &s,
            "material.instance",
            &json!({"base": rev_wgsl, "key": "add-new-surface"}),
            |proj| {
                add_surface_asset(&tmp.0, proj, "moss_tex", 1, [60, 120, 70, 255])?;
                proj.material_instances
                    .get_mut("aged_bronze")
                    .unwrap()
                    .base_surface = Some("moss_tex".into());
                Ok(json!({}))
            },
        )?;
        let rev_surf = edit_surf.text("revision")?.to_string();
        let s = db.session("ada", &s.id)?;
        let fourth = prepare(&db, &s, &rev_surf)?;
        assert!(fourth.cooked, "new surface asset must trigger cook");
        assert_ne!(fourth.hashes.cook_key, first.hashes.cook_key);
        assert_ne!(fourth.hashes.materials, third.hashes.materials);

        Ok(())
    }
}
