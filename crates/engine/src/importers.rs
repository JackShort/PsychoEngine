//! Optional 3D model, prototype, FBX, KTX2 and embedded GLB surface importer host.
//!
//! Core `engine` stays free of heavy/C++ 3D interchange parsers (`gltf`, `ufbx`,
//! `basisu`, `ruzstd`, `openusd`, `draco-core`, `meshopt`) by dispatching through
//! an [`ImporterHost`] registered at startup by the `pe-importers` plugin.

use crate::error::Args;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};
use world::Project;

/// Cooked visual models, pooled texture layers, and geometry usage summary for a project.
#[derive(Default)]
pub struct CookedModels {
    pub models: BTreeMap<String, art::visual::Imported>,
    pub materials: Vec<(art::material::Layer, Vec<u8>)>,
    pub usage: Value,
}

/// Extracted PBR maps from one material inside a self-contained GLB (directly or in a ZIP).
pub struct EmbeddedSurfaceSelection {
    pub maps: crate::surfaces::Maps,
    pub material: u32,
    pub file: Option<String>,
}

impl EmbeddedSurfaceSelection {
    pub fn report(&self, report: &mut Value) {
        report["material"] = json!(self.material);
        if let Some(file) = &self.file {
            report["file"] = json!(file);
        }
        if let Some(image) = &self.maps.color {
            report["sourceSize"] = json!([image.width(), image.height()]);
        }
    }
}

/// Optional 3D/texture interchange backend registered by the compiled `pe-importers` plugin.
pub trait ImporterHost: Send + Sync + 'static {
    fn is_ktx(&self, bytes: &[u8]) -> bool;
    fn decode_ktx_rgba(&self, bytes: &[u8]) -> Result<image::RgbaImage>;
    fn parse_static_gltf(&self, bytes: &[u8], settings: &Value) -> Result<art::Mesh>;
    fn decode_prototype(&self, bytes: &[u8], settings: &Value) -> Result<[art::Mesh; 2]>;
    fn import_prototype(&self, root: &Path, project: &mut Project, args: &Value) -> Result<Value>;
    fn select_embedded_surface(
        &self,
        raw: &[u8],
        settings: &Value,
    ) -> Result<EmbeddedSurfaceSelection>;
    fn for_project(&self, root: &Path, project: &Project) -> Result<CookedModels>;
    fn imported_mesh(&self, root: &Path, asset: &world::Asset) -> Result<art::visual::Imported>;
    fn decode_imported_mesh(
        &self,
        asset: &world::Asset,
        bytes: &[u8],
    ) -> Result<art::visual::Imported>;
    /// A model package with other geometry and the same images. `change` gets the decoded model
    /// and returns the new one, whose materials name their images by the same numbers.
    fn derive_model(
        &self,
        asset: &world::Asset,
        bytes: &[u8],
        change: &mut dyn FnMut(art::visual::Imported) -> Result<art::visual::Imported>,
    ) -> Result<Vec<u8>>;
    fn from_fab(&self, root: &Path, project: &mut Project, args: &Value) -> Result<Value>;
    fn import_local_with_limit(
        &self,
        file: &str,
        raw: &[u8],
        settings: &Value,
        max_file: u64,
    ) -> Result<(Vec<u8>, Value)>;
    fn describe_model(&self, file: &str, raw: &[u8], settings: &Value) -> Result<Value>;
    fn separate_motion(&self, settings: &mut Value, report: &mut Value);
    fn compressed_gltf(&self, bytes: &[u8]) -> bool;
    fn prep_requested(&self, settings: &Value) -> bool;
    fn validate_preserved(&self, project: &Project) -> Result<()>;
    fn texture_usage(&self, root: &Path, project: &Project) -> Result<Value>;
    fn compare_live(
        &self,
        root: &Path,
        old: &Project,
        next: &Project,
        keep_collider: bool,
    ) -> Result<Value>;
    fn clusters_warning(
        &self,
        project: &Project,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<Value>>;
}

fn importer_host_store() -> &'static RwLock<Option<Arc<dyn ImporterHost>>> {
    static HOST: OnceLock<RwLock<Option<Arc<dyn ImporterHost>>>> = OnceLock::new();
    HOST.get_or_init(|| RwLock::new(None))
}

/// Register the compiled `pe-importers` host implementation (idempotent).
pub fn register_importer_host<H: ImporterHost>(host: H) {
    let mut slot = importer_host_store().write().expect("importer host lock");
    *slot = Some(Arc::new(host));
}

fn importer_host() -> Option<Arc<dyn ImporterHost>> {
    importer_host_store()
        .read()
        .expect("importer host lock")
        .clone()
}

const KTX_MAGIC: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

fn has_exported_models(project: &Project) -> bool {
    let stamped = world::levels::stream::stamped_visuals(project);
    project.assets.iter().any(|(name, a)| {
        matches!(a.format.as_str(), "glb" | "gltf" | "model")
            && (stamped.iter().any(|(_, v)| v.uses(name))
                || project
                    .scene
                    .entities
                    .iter()
                    .any(|e| e.components.visual.as_ref().is_some_and(|v| v.uses(name))))
    })
}

pub fn is_ktx(bytes: &[u8]) -> bool {
    if let Some(host) = importer_host() {
        return host.is_ktx(bytes);
    }
    bytes.len() >= KTX_MAGIC.len()
        && bytes[..5] == KTX_MAGIC[..5]
        && bytes[7..12] == KTX_MAGIC[7..]
}

pub fn decode_ktx_rgba(bytes: &[u8]) -> Result<image::RgbaImage> {
    if let Some(host) = importer_host() {
        return host.decode_ktx_rgba(bytes);
    }
    bail!("KTX2 texture decoding requires the pe-importers plugin")
}

pub fn parse_static_gltf(bytes: &[u8], settings: &Value) -> Result<art::Mesh> {
    if let Some(host) = importer_host() {
        return host.parse_static_gltf(bytes, settings);
    }
    bail!("static glTF/GLB parsing requires the pe-importers plugin")
}

pub fn decode_prototype(bytes: &[u8], settings: &Value) -> Result<[art::Mesh; 2]> {
    if let Some(host) = importer_host() {
        return host.decode_prototype(bytes, settings);
    }
    let page: art::scene::Page = serde_json::from_value(settings["page"].clone())?;
    let g = art::scene::Geometry::decode(&page, bytes).map_err(anyhow::Error::msg)?;
    ensure!(g.clusters.len() == 2, "expected two levels of geometry");
    let mut mesh = [art::Mesh::default(), art::Mesh::default()];
    for (c, m) in g.clusters.iter().zip(&mut mesh) {
        let idx = &g.mesh.indices[c.coarse[0] as usize..][..c.coarse[1] as usize];
        let first = *idx.iter().min().context("empty model")?;
        let last = *idx.iter().max().context("empty model")?;
        m.verts
            .extend_from_slice(&g.mesh.verts[first as usize..=last as usize]);
        m.indices.extend(idx.iter().map(|v| v - first));
        ensure!(
            m.verts
                .iter()
                .all(|v| (32..64).contains(&v.finish[2])
                    && v.pos.iter().all(|x| x.is_finite())),
            "invalid model geometry"
        );
    }
    Ok(mesh)
}

pub fn import_prototype(root: &Path, project: &mut Project, args: &Value) -> Result<Value> {
    if let Some(host) = importer_host() {
        return host.import_prototype(root, project, args);
    }
    bail!("prototype import requires the pe-importers plugin")
}

pub fn select_embedded_surface(raw: &[u8], settings: &Value) -> Result<EmbeddedSurfaceSelection> {
    if let Some(host) = importer_host() {
        return host.select_embedded_surface(raw, settings);
    }
    bail!("embedded GLB surface selection requires the pe-importers plugin")
}

pub fn for_project(root: &Path, project: &Project) -> Result<CookedModels> {
    if let Some(host) = importer_host() {
        return host.for_project(root, project);
    }
    if !has_exported_models(project) {
        return Ok(CookedModels::default());
    }
    bail!("model cooking requires the pe-importers plugin")
}

pub fn imported_mesh(root: &Path, asset: &world::Asset) -> Result<art::visual::Imported> {
    if let Some(host) = importer_host() {
        return host.imported_mesh(root, asset);
    }
    bail!("imported mesh inspection requires the pe-importers plugin")
}

pub fn decode_imported_mesh(asset: &world::Asset, bytes: &[u8]) -> Result<art::visual::Imported> {
    if let Some(host) = importer_host() {
        return host.decode_imported_mesh(asset, bytes);
    }
    bail!("imported mesh decoding requires the pe-importers plugin")
}

/// Build a new model package from an imported one. Its images are carried over as they are, so
/// both share one set of textures at run time.
pub fn derive_model(
    asset: &world::Asset,
    bytes: &[u8],
    change: &mut dyn FnMut(art::visual::Imported) -> Result<art::visual::Imported>,
) -> Result<Vec<u8>> {
    if let Some(host) = importer_host() {
        return host.derive_model(asset, bytes, change);
    }
    bail!("deriving a model requires the pe-importers plugin")
}

pub fn from_fab(root: &Path, project: &mut Project, args: &Value) -> Result<Value> {
    if let Some(host) = importer_host() {
        return host.from_fab(root, project, args);
    }
    bail!("Fab model import requires the pe-importers plugin")
}

pub fn import_local_with_limit(
    file: &str,
    raw: &[u8],
    settings: &Value,
    max_file: u64,
) -> Result<(Vec<u8>, Value)> {
    if let Some(host) = importer_host() {
        return host.import_local_with_limit(file, raw, settings, max_file);
    }
    bail!("3D model import requires the pe-importers plugin")
}

pub fn describe_model(file: &str, raw: &[u8], settings: &Value) -> Result<Value> {
    if let Some(host) = importer_host() {
        return host.describe_model(file, raw, settings);
    }
    bail!("3D model inspection requires the pe-importers plugin")
}

pub fn separate_motion(settings: &mut Value, report: &mut Value) {
    if let Some(host) = importer_host() {
        host.separate_motion(settings, report);
    }
}

pub fn compressed_gltf(bytes: &[u8]) -> bool {
    importer_host().is_some_and(|host| host.compressed_gltf(bytes))
}

pub fn prep_requested(settings: &Value) -> bool {
    importer_host().is_some_and(|host| host.prep_requested(settings))
}

pub fn validate_preserved(project: &Project) -> Result<()> {
    if let Some(host) = importer_host() {
        return host.validate_preserved(project);
    }
    let needs_host = project.assets.iter().any(|(name, asset)| {
        name.starts_with("archive.") || asset.settings.get("inputs").is_some()
    });
    if needs_host {
        bail!("preserved model validation requires the pe-importers plugin");
    }
    Ok(())
}

pub fn texture_usage(root: &Path, project: &Project) -> Result<Value> {
    if let Some(host) = importer_host() {
        return host.texture_usage(root, project);
    }
    const MAX_TEXTURES: usize = art::material::MAX_LAYERS;
    let mut levels = Vec::new();
    crate::levels::each_scope(project, |level, scene| {
        if has_exported_models(scene) {
            bail!("model texture usage requires the pe-importers plugin");
        }
        let mut used = BTreeSet::new();
        let mut arrays = 0usize;
        let mut tiles = 0usize;
        for a in scene.assets.values().filter(|a| a.format == "surface") {
            used.insert(a.settings.int("slot", 255)?);
            let raw = crate::assets::bytes(root, a)?;
            let stack = art::material::parse(&raw).map_err(anyhow::Error::msg)?;
            let pages = art::material::tiled::stream_pages(&raw).map_err(anyhow::Error::msg)?;
            let virtual_edge = art::material::tiled::check_pages(&pages, stack[0].flags)
                .map_err(anyhow::Error::msg)?;
            arrays += art::material::detail::stack(&stack)
                .map_err(anyhow::Error::msg)?
                .map_or(0, art::material::detail::paired_bc7_bytes);
            tiles += virtual_edge.map_or(0, |e| {
                2 * art::material::tiled::total_tiles(e) as usize
                    * art::material::tiled::tile_bytes(art::material::block::Format::Bc7)
            });
        }
        let unique = used.len();
        let surfaces: Vec<_> = scene
            .assets
            .iter()
            .filter(|(_, a)| a.format == "surface")
            .map(|(k, _)| k.clone())
            .take(32)
            .collect();
        let texture_pool = scene.budgets().rendering.texture_pool_mib as usize * 1024 * 1024;
        let report = json!({
            "memory": {
                "detailArrayBytes": arrays,
                "virtualTileBytes": tiles,
                "texturePoolBytes": texture_pool,
                "fits": arrays + tiles <= texture_pool
            },
            "limit": MAX_TEXTURES,
            "browser": {"limit": art::material::BROWSER_LAYERS, "needs": used.last().map_or(0, |slot| slot + 1)},
            "stored": unique,
            "unique": unique,
            "free": MAX_TEXTURES.saturating_sub(unique),
            "over": unique.saturating_sub(MAX_TEXTURES),
            "surfaces": {"layers": unique, "assets": surfaces},
            "models": [],
            "shared": []
        });
        levels.push((level.map(str::to_owned), unique, report));
        Ok(())
    })?;
    levels.sort_by(|(a, x, _), (b, y, _)| y.cmp(x).then(a.cmp(b)));
    let (level, _, fullest) = levels.first().context("no level to report")?;
    let mut out = fullest.clone();
    let needs = levels.iter().filter_map(|(_, _, r)| r["browser"]["needs"].as_u64()).max();
    out["browser"]["needs"] = json!(needs);
    if level.is_some() {
        out["level"] = json!(level);
        out["levels"] = levels
            .iter()
            .take(32)
            .map(|(level, u, _)| json!({"level": level, "stored": u, "unique": u}))
            .collect();
        out["levelCount"] = json!(levels.len());
    }
    Ok(out)
}

pub fn compare_live(
    root: &Path,
    old: &Project,
    next: &Project,
    keep_collider: bool,
) -> Result<Value> {
    if let Some(host) = importer_host() {
        return host.compare_live(root, old, next, keep_collider);
    }
    const HISTORIES: &[&str] = &[
        "visuals",
        "materials",
        "motionVectors",
        "shadows",
        "depthHistory",
        "temporalAA",
        "indirectLighting",
    ];
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    if old.scene.entities != next.scene.entities {
        let mut checked = BTreeSet::new();
        for e in old.scene.entities.iter().chain(&next.scene.entities) {
            if !checked.insert(e.id.as_str()) {
                continue;
            }
            let a = old.by_id(&e.id);
            let b = next.by_id(&e.id);
            let shape = |p: &world::Entity| {
                world::fingerprint(&(
                    &p.components.collider,
                    p.components.body.as_ref().map(|x| &x.shape),
                ))
            };
            let collides =
                |p: &world::Entity| p.components.body.is_some() || p.components.collider.is_some();
            if (a.is_some_and(collides) || b.is_some_and(collides)) && a.map(shape) != b.map(shape)
            {
                issues.push(json!({
                    "id": e.id,
                    "code": "collider_changed",
                    "message": "Physical collision geometry changed. A model swap cannot change the running physics world"
                }));
            }
        }
        issues.push(json!({
            "id": "scene",
            "code": "scene_changed",
            "message": "Keep the same entities, references and components for a live model swap"
        }));
    }
    let stale = |p: &Project| {
        crate::plugin::global_author_registry()
            .stale_collision_fits(p)
            .unwrap_or_else(|| crate::assets::stale_collision_fits(p))
    };
    let prior = stale(old);
    let current = stale(next);
    for record in current.as_array().into_iter().flatten() {
        if prior.as_array().is_some_and(|rows| rows.contains(record)) {
            continue;
        }
        let item = json!({
            "id": record["id"],
            "code": "stale_collision_fit",
            "fit": record,
            "message": "A fitted collider references the previous mesh. Set keepCollider to retain it, then regenerate with geometry.fit when needed."
        });
        if keep_collider {
            warnings.push(item);
        } else {
            issues.push(item);
        }
    }
    if old.game != next.game || old.simulation_id() != next.simulation_id() {
        issues.push(json!({
            "id": "game",
            "code": "simulation_changed",
            "message": "Game settings, rules, replay inputs or motion timing changed"
        }));
    }
    if old.ui != next.ui {
        warnings.push(json!({
            "code": "ui_unchanged",
            "message": "The active interface stays in place. Use ui.reload for interface changes."
        }));
    }
    let is_model = |a: &world::Asset| matches!(a.format.as_str(), "glb" | "gltf" | "model");
    let mut changed = Vec::new();
    for key in old
        .assets
        .keys()
        .chain(next.assets.keys())
        .collect::<BTreeSet<_>>()
    {
        let from = old.assets.get(key);
        let to = next.assets.get(key);
        if from == to {
            continue;
        }
        if crate::assets::users(old, key).is_empty() && crate::assets::users(next, key).is_empty() {
            continue;
        }
        if from.zip(to).is_some_and(|(a, b)| is_model(a) && is_model(b)) {
            bail!("live model comparison requires the pe-importers plugin");
        } else if from.into_iter().chain(to).all(|v| v.format == "surface") {
            if let Some((a, b)) = from.zip(to)
                && a.settings["slot"] != b.settings["slot"]
            {
                issues.push(json!({
                    "id": key,
                    "code": "slot_changed",
                    "message": "A named PBR surface must keep its original slot"
                }));
            }
        } else {
            issues.push(json!({
                "id": key,
                "code": "incompatible_asset",
                "message": "Only Visual models and PBR surface data can change in this operation"
            }));
        }
        changed.push(json!({
            "id": key,
            "from": from.map(|v| &v.digest),
            "to": to.map(|v| &v.digest)
        }));
    }
    Ok(json!({
        "compatible": issues.is_empty(),
        "issues": issues,
        "warnings": warnings,
        "models": [],
        "invalidates": HISTORIES,
        "changed": changed
    }))
}

pub fn clusters_warning(
    project: &Project,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Option<Value>> {
    if let Some(host) = importer_host() {
        return host.clusters_warning(project, files);
    }
    Ok(None)
}
