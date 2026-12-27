//! Unified multi-resource live editing. Decomposes a build pair into compatible
//! live swaps (plugins, models, UI, runtime params), rejects incompatible edits
//! before touching the running browser, and rolls back earlier consumers in
//! reverse order if a later step fails.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use world::ParamSource;

/// Parsed key for a virtual material page in a build manifest:
/// `materials/<slot>-v<level>-<x>-<y>.mat` or
/// `levels/<20-lower-hex>/materials/<slot>-v<level>-<x>-<y>.mat`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct VirtualPageKey {
    pub prefix: String,
    pub slot: u32,
    pub level: u32,
    pub x: u32,
    pub y: u32,
}

pub(super) fn parse_virtual_page_name(name: &str) -> Option<VirtualPageKey> {
    let (prefix, rest) = if let Some(after) = name.strip_prefix("levels/") {
        let (hex, tail) = after.split_once('/')?;
        if hex.len() != 20
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        (format!("levels/{hex}/"), tail)
    } else {
        (String::new(), name)
    };
    let stem = rest.strip_prefix("materials/")?.strip_suffix(".mat")?;
    let (slot_s, coords) = stem.split_once("-v")?;
    let mut parts = coords.split('-');
    let level_s = parts.next()?;
    let x_s = parts.next()?;
    let y_s = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let parse_u32 = |s: &str| {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            None
        } else {
            s.parse::<u32>().ok()
        }
    };
    Some(VirtualPageKey {
        prefix,
        slot: parse_u32(slot_s)?,
        level: parse_u32(level_s)?,
        x: parse_u32(x_s)?,
        y: parse_u32(y_s)?,
    })
}

fn looks_like_virtual_page(name: &str) -> bool {
    let tail = name
        .strip_prefix("levels/")
        .and_then(|rest| rest.split_once('/').map(|(_, t)| t))
        .unwrap_or(name);
    tail.starts_with("materials/") && tail.ends_with(".mat") && tail.contains("-v")
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VirtualPageEntry {
    pub name: String,
    pub key: VirtualPageKey,
    pub bytes: u64,
    pub sha256: String,
    pub path: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct VirtualPageInventory {
    pub pages: BTreeMap<String, VirtualPageEntry>,
    pub slots: BTreeSet<u32>,
}

impl VirtualPageInventory {
    /// Extract and validate every virtual-texture page entry from a build
    /// manifest. Returns the verified inventory alongside any schema/routing
    /// issues so preflight catches malformed manifests before touching a live
    /// player.
    pub(super) fn from_manifest(manifest: &Value, build: &str) -> (Self, Vec<Value>) {
        let mut inv = Self::default();
        let mut issues = Vec::new();
        let is_native = manifest["kind"] == "local-native";
        let Some(files) = manifest["files"].as_object() else {
            return (inv, issues);
        };
        for (name, entry) in files {
            if !looks_like_virtual_page(name) {
                continue;
            }
            let Some(key) = parse_virtual_page_name(name) else {
                issues.push(json!({
                    "domain": "materials",
                    "code": "invalid_virtual_page",
                    "id": name,
                    "message": format!("Malformed virtual texture page name {name:?}"),
                }));
                continue;
            };
            let bytes = entry["bytes"].as_u64().unwrap_or(0);
            if bytes == 0 || bytes > 512 * 1024 * 1024 {
                issues.push(json!({
                    "domain": "materials",
                    "code": "invalid_virtual_page",
                    "id": name,
                    "message": format!("Virtual texture page {name:?} has invalid byte length {bytes}"),
                }));
                continue;
            }
            let Some(sha256) = entry["sha256"].as_str().filter(|s| is_sha256_hex(s)) else {
                issues.push(json!({
                    "domain": "materials",
                    "code": "invalid_virtual_page",
                    "id": name,
                    "message": format!("Virtual texture page {name:?} is missing a valid SHA-256 seal"),
                }));
                continue;
            };
            let resolved_path = match entry.get("path").and_then(Value::as_str) {
                Some(p) => {
                    let expected_web = format!("app-{build}/{name}");
                    let safe_segments = !p.is_empty()
                        && !p.starts_with('/')
                        && p.split('/')
                            .all(|seg| !seg.is_empty() && seg != "." && seg != ".." && !seg.contains(['\\', ':', '\0']));
                    let matches_target = if is_native {
                        p == name
                    } else {
                        p == expected_web || p == name
                    };
                    if !safe_segments || !matches_target {
                        issues.push(json!({
                            "domain": "materials",
                            "code": "invalid_virtual_page",
                            "id": name,
                            "message": format!("Virtual texture page {name:?} path {p:?} does not match build {build}"),
                        }));
                        continue;
                    }
                    p.to_string()
                }
                None => name.clone(),
            };
            inv.slots.insert(key.slot);
            inv.pages.insert(
                name.clone(),
                VirtualPageEntry {
                    name: name.clone(),
                    key,
                    bytes,
                    sha256: sha256.to_string(),
                    path: resolved_path,
                },
            );
        }
        (inv, issues)
    }

    /// Resolve a requested virtual page name against this build's verified pins.
    #[cfg(test)]
    pub(super) fn resolve(&self, name: &str) -> Option<&VirtualPageEntry> {
        parse_virtual_page_name(name)?;
        self.pages.get(name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct VirtualTextureTransition {
    pub old_pages: usize,
    pub next_pages: usize,
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub unchanged: usize,
    pub old_slots: BTreeSet<u32>,
    pub next_slots: BTreeSet<u32>,
    pub colliding_slots: BTreeSet<u32>,
    pub admits_virtual: bool,
    pub drops_virtual: bool,
    pub cache_reset_required: bool,
}

impl VirtualTextureTransition {
    pub(super) fn between(old: &VirtualPageInventory, next: &VirtualPageInventory) -> Self {
        let mut added = 0usize;
        let mut removed = 0usize;
        let mut modified = 0usize;
        let mut unchanged = 0usize;
        let mut colliding_slots = BTreeSet::new();
        for (name, next_entry) in &next.pages {
            match old.pages.get(name) {
                None => {
                    added += 1;
                    if old.slots.contains(&next_entry.key.slot) {
                        colliding_slots.insert(next_entry.key.slot);
                    }
                }
                Some(old_entry) if old_entry.sha256 == next_entry.sha256 => {
                    unchanged += 1;
                }
                Some(_) => {
                    modified += 1;
                    colliding_slots.insert(next_entry.key.slot);
                }
            }
        }
        for (name, old_entry) in &old.pages {
            if !next.pages.contains_key(name) {
                removed += 1;
                if next.slots.contains(&old_entry.key.slot) {
                    colliding_slots.insert(old_entry.key.slot);
                }
            }
        }
        let old_pages = old.pages.len();
        let next_pages = next.pages.len();
        Self {
            old_pages,
            next_pages,
            added,
            removed,
            modified,
            unchanged,
            old_slots: old.slots.clone(),
            next_slots: next.slots.clone(),
            colliding_slots,
            admits_virtual: old_pages == 0 && next_pages > 0,
            drops_virtual: old_pages > 0 && next_pages == 0,
            cache_reset_required: added > 0 || removed > 0 || modified > 0,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.old_pages > 0 || self.next_pages > 0
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "oldPages": self.old_pages,
            "nextPages": self.next_pages,
            "added": self.added,
            "removed": self.removed,
            "modified": self.modified,
            "unchanged": self.unchanged,
            "oldSlots": self.old_slots,
            "nextSlots": self.next_slots,
            "collidingSlots": self.colliding_slots,
            "admitsVirtual": self.admits_virtual,
            "dropsVirtual": self.drops_virtual,
            "cacheResetRequired": self.cache_reset_required,
        })
    }

    pub(super) fn route_meta(&self, rollback: bool) -> Value {
        let (pages, slots) = if rollback {
            (self.old_pages, &self.old_slots)
        } else {
            (self.next_pages, &self.next_slots)
        };
        json!({
            "resetCache": self.cache_reset_required,
            "pageCount": pages,
            "slots": slots,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) enum PlannedStep {
    SceneSwap {
        changed_entities: Vec<String>,
        environment_changed: bool,
        pose_mode: String,
    },
    MaterialSwap {
        changed: Vec<Value>,
    },
    ModelSwap {
        changed: Vec<Value>,
        keep_collider: bool,
    },
    ProgramSwap {
        from_sha: String,
        to_sha: String,
    },
    UiSwap {
        digest: String,
        path: String,
    },
    ParamSwap {
        values: serde_json::Map<String, Value>,
        preview: bool,
        /// Previews to drop, so each parameter shows its committed value again.
        clear_preview: Vec<String>,
    },
}

impl PlannedStep {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::SceneSwap { .. } => "sceneSwap",
            Self::MaterialSwap { .. } => "materialSwap",
            Self::ModelSwap { .. } => "modelSwap",
            Self::ProgramSwap { .. } => "programSwap",
            Self::UiSwap { .. } => "uiSwap",
            Self::ParamSwap { .. } => "paramSwap",
        }
    }
    pub(super) fn summary(&self) -> Value {
        match self {
            Self::SceneSwap {
                changed_entities,
                environment_changed,
                pose_mode,
            } => json!({
                "kind": "sceneSwap",
                "changedEntities": changed_entities,
                "environmentChanged": environment_changed,
                "poseMode": pose_mode,
            }),
            Self::MaterialSwap { changed } => json!({
                "kind": "materialSwap",
                "changed": changed,
            }),
            Self::ModelSwap {
                changed,
                keep_collider,
            } => json!({
                "kind": "modelSwap",
                "changed": changed,
                "keepCollider": keep_collider,
            }),
            Self::ProgramSwap { from_sha, to_sha } => json!({
                "kind": "programSwap",
                "from": from_sha,
                "to": to_sha,
            }),
            Self::UiSwap { digest, path } => json!({
                "kind": "uiSwap",
                "digest": digest,
                "path": path,
            }),
            Self::ParamSwap { values, preview, clear_preview } => json!({
                "kind": "paramSwap",
                "keys": values.keys().collect::<Vec<_>>(),
                "preview": preview,
                "clearPreview": clear_preview,
            }),
        }
    }
}

pub(super) struct UpdatePlan {
    pub from_build: String,
    pub build: String,
    pub from_revision: String,
    pub revision: String,
    pub compatible: bool,
    pub restart_required: bool,
    pub steps: Vec<PlannedStep>,
    pub issues: Vec<Value>,
    pub warnings: Vec<Value>,
    pub virtual_texture: VirtualTextureTransition,
    pub reused_files: usize,
    pub reused_bytes: u64,
    pub rebuilt_files: usize,
    pub rebuilt_bytes: u64,
    pub elapsed_ms: u64,
}

impl UpdatePlan {
    pub(super) fn to_json(&self) -> Value {
        let mut out = json!({
            "fromBuild": self.from_build,
            "build": self.build,
            "fromRevision": self.from_revision,
            "revision": self.revision,
            "compatible": self.compatible,
            "restartRequired": self.restart_required,
            "steps": self.steps.iter().map(PlannedStep::summary).collect::<Vec<_>>(),
            "reused": {"files": self.reused_files, "bytes": self.reused_bytes},
            "rebuilt": {"files": self.rebuilt_files, "bytes": self.rebuilt_bytes},
            "issues": self.issues,
            "warnings": self.warnings,
            "elapsedMs": self.elapsed_ms,
        });
        if self.virtual_texture.active() {
            out["virtualTexture"] = self.virtual_texture.to_json();
        }
        out
    }
}

fn manifest_diff(old: &Value, next: &Value) -> (usize, u64, usize, u64) {
    let (mut reused_n, mut reused_b, mut rebuilt_n, mut rebuilt_b) = (0usize, 0u64, 0usize, 0u64);
    let old_files = old["files"].as_object();
    let Some(next_files) = next["files"].as_object() else {
        return (0, 0, 0, 0);
    };
    for (name, entry) in next_files {
        let bytes = entry["bytes"].as_u64().unwrap_or(0);
        let same = old_files
            .and_then(|m| m.get(name))
            .is_some_and(|prev| prev["sha256"] == entry["sha256"]);
        if same {
            reused_n += 1;
            reused_b += bytes;
        } else {
            rebuilt_n += 1;
            rebuilt_b += bytes;
        }
    }
    (reused_n, reused_b, rebuilt_n, rebuilt_b)
}

fn changed_entity_ids(old: &world::Project, next: &world::Project) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for e in old.scene.entities.iter().chain(&next.scene.entities) {
        if old.by_id(&e.id) != next.by_id(&e.id) {
            ids.insert(e.id.clone());
        }
    }
    ids.into_iter().collect()
}

fn scene_swap_compatible(old: &Snapshot, next: &Snapshot) -> std::result::Result<(), String> {
    let old_renderer = old.manifest["renderer"].as_str().unwrap_or("spatial");
    let next_renderer = next.manifest["renderer"].as_str().unwrap_or("spatial");
    if old_renderer != next_renderer {
        return Err("Renderer mode changed (spatial vs planar); restart required".into());
    }
    if old.project.game.id != next.project.game.id
        || old.project.game.scene != next.project.game.scene
        || old.project.game.play.is_some() != next.project.game.play.is_some()
    {
        return Err("Game identity, scene ID or simulation mode changed; restart required".into());
    }
    Ok(())
}

/// Detect manifest-only visual/material changes (such as re-cooked surface maps
/// or virtual-texture page updates where project JSON stayed identical).
fn manifest_materials_changed(old: &Value, next: &Value) -> bool {
    let old_files = old["files"].as_object();
    let next_files = next["files"].as_object();
    let is_material_asset = |name: &str| {
        name == "scenery.json"
            || name == "world.sky"
            || name.starts_with("materials/")
            || name.contains("/materials/")
    };
    let mut keys = BTreeSet::new();
    if let Some(m) = old_files {
        keys.extend(m.keys().filter(|k| is_material_asset(k)).cloned());
    }
    if let Some(m) = next_files {
        keys.extend(m.keys().filter(|k| is_material_asset(k)).cloned());
    }
    keys.into_iter().any(|k| {
        old_files.and_then(|m| m.get(&k)).map(|v| &v["sha256"])
            != next_files.and_then(|m| m.get(&k)).map(|v| &v["sha256"])
    })
}

#[cfg(test)]
pub(super) fn plan_between(
    root: &std::path::Path,
    from_build: &str,
    build: &str,
    old: &Snapshot,
    next: &Snapshot,
    keep_collider: bool,
    params_arg: Option<&Value>,
    preview_params: bool,
) -> Result<UpdatePlan> {
    plan_between_with_pose(
        root,
        from_build,
        build,
        old,
        next,
        keep_collider,
        params_arg,
        preview_params,
        None,
        "preserve",
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_between_with_pose(
    root: &std::path::Path,
    from_build: &str,
    build: &str,
    old: &Snapshot,
    next: &Snapshot,
    keep_collider: bool,
    params_arg: Option<&Value>,
    preview_params: bool,
    clear_arg: Option<&Value>,
    pose_mode: &str,
) -> Result<UpdatePlan> {
    let started = Instant::now();
    let (reused_files, reused_bytes, rebuilt_files, rebuilt_bytes) =
        manifest_diff(&old.manifest, &next.manifest);
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let mut steps = Vec::new();
    let mut restart_required = false;

    if let Err(why) = world::PoseMode::parse(pose_mode) {
        issues.push(json!({
            "domain": "scene",
            "code": "invalid_pose_mode",
            "message": why,
        }));
    }

    // 1. Player Wasm/JS engine runtime seal must match for web in-place live updates.
    // Native desktop (`local-native`) manifests omit Wasm/JS files; the native
    // player binary itself hosts the engine runtime.
    let old_native = old.manifest["kind"] == "local-native";
    let next_native = next.manifest["kind"] == "local-native";
    if old_native != next_native {
        restart_required = true;
        issues.push(json!({
            "domain": "program",
            "code": "target_kind_changed",
            "message": "Build target kind changed (web vs local-native); restart required",
        }));
    } else if !old_native {
        for filename in ["player_bg.wasm", "player.js", "runtime.mjs"] {
            let a = old.manifest["files"][filename]["sha256"].as_str();
            let b = next.manifest["files"][filename]["sha256"].as_str();
            if a.is_none() || a != b {
                restart_required = true;
                issues.push(json!({
                    "domain": "program",
                    "code": "program_changed",
                    "id": filename,
                    "message": format!("Player runtime changed ({filename}); restart required"),
                }));
            }
        }
    }

    // 1a. Validate virtual-texture page routing and diff across builds.
    let (old_vt, old_vt_issues) = VirtualPageInventory::from_manifest(&old.manifest, from_build);
    let (next_vt, next_vt_issues) = VirtualPageInventory::from_manifest(&next.manifest, build);
    issues.extend(next_vt_issues);
    for issue in old_vt_issues {
        warnings.push(json!({
            "code": "rollback_virtual_page_invalid",
            "id": issue["id"],
            "message": format!("Prior build has invalid virtual page entry: {}", issue["message"].as_str().unwrap_or_default()),
        }));
    }
    let virtual_texture = VirtualTextureTransition::between(&old_vt, &next_vt);

    // 1b. Gameplay bytecode (`orders.psbc`) changes can hot-swap via ProgramSwap!
    let old_code_sha = old.manifest["files"]["orders.psbc"]["sha256"].as_str();
    let next_code_sha = next.manifest["files"]["orders.psbc"]["sha256"].as_str();
    let mut program_step = None;
    if old_code_sha != next_code_sha {
        match (old_code_sha, next_code_sha) {
            (Some(from_sha), Some(to_sha)) => {
                if old.project.game.id != next.project.game.id
                    || old.project.game.play.is_some() != next.project.game.play.is_some()
                {
                    restart_required = true;
                    issues.push(json!({
                        "domain": "program",
                        "code": "program_changed",
                        "id": "orders.psbc",
                        "message": "Gameplay mode changed alongside orders.psbc; restart required",
                    }));
                } else {
                    program_step = Some(PlannedStep::ProgramSwap {
                        from_sha: from_sha.to_string(),
                        to_sha: to_sha.to_string(),
                    });
                }
            }
            _ => {
                restart_required = true;
                issues.push(json!({
                    "domain": "program",
                    "code": "program_changed",
                    "id": "orders.psbc",
                    "message": "Missing orders.psbc seal; restart required",
                }));
            }
        }
    }

    // 2. Decompose scene / material / model changes (normalizing out UI and scripts).
    let old_models = old.project.clone();
    let mut next_models = next.project.clone();
    next_models.ui = old_models.ui.clone();
    next_models.scripts = old_models.scripts.clone();
    let model_report =
        crate::importers::compare_live(root, &old_models, &next_models, keep_collider)?;
    if let Some(w) = model_report["warnings"].as_array() {
        warnings.extend(w.iter().cloned());
    }
    let materials_changed = old.project.materials != next.project.materials
        || old.project.material_instances != next.project.material_instances
        || old.project.material_functions != next.project.material_functions
        || old.project.game.gpu != next.project.game.gpu;
    // The foundation, and the pages that a model or its details have of their own.
    let geometry = |s: &Snapshot| -> BTreeMap<String, Value> {
        s.manifest["files"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| k.starts_with("scenery/") && k.ends_with(".mesh"))
            .map(|(k, v)| (k.clone(), v["sha256"].clone()))
            .collect()
    };
    let same_geometry = geometry(old) == geometry(next) && same_pages(old, from_build, next, build);
    if !materials_changed && model_report.flag("compatible") {
        if let Some(changed) = model_report["changed"].as_array()
            && !changed.is_empty()
        {
            let surfaces_only = changed.iter().all(|row| {
                row.opt("id")
                    .and_then(|id| next.project.assets.get(id).or_else(|| old.project.assets.get(id)))
                    .is_some_and(|a| a.format == "surface")
            });
            if surfaces_only && same_geometry {
                steps.push(PlannedStep::MaterialSwap {
                    changed: changed.clone(),
                });
            } else {
                steps.push(PlannedStep::ModelSwap {
                    changed: changed.clone(),
                    keep_collider,
                });
            }
        } else if !same_geometry {
            steps.push(PlannedStep::ModelSwap {
                changed: vec![],
                keep_collider,
            });
        } else if virtual_texture.cache_reset_required
            || manifest_materials_changed(&old.manifest, &next.manifest)
        {
            let changed: Vec<Value> = virtual_texture
                .next_slots
                .union(&virtual_texture.old_slots)
                .map(|slot| json!({"slot": slot, "virtualTexture": true}))
                .collect();
            steps.push(PlannedStep::MaterialSwap { changed });
        }
    } else if materials_changed || old_models != next_models {
        match scene_swap_compatible(old, next) {
            Ok(()) => {
                let changed_entities = changed_entity_ids(&old.project, &next.project);
                let environment_changed =
                    old.project.game.environment != next.project.game.environment;
                steps.push(PlannedStep::SceneSwap {
                    changed_entities,
                    environment_changed,
                    pose_mode: pose_mode.to_string(),
                });
            }
            Err(why) => {
                restart_required = true;
                issues.push(json!({
                    "domain": "scene",
                    "code": "incompatible_scene_swap",
                    "message": why,
                }));
            }
        }
    }

    if let Some(step) = program_step {
        steps.push(step);
    }

    // 4. Decompose portable UI changes.
    let old_ui_sha = old.manifest["files"]["interface.pui"]["sha256"].as_str();
    let next_ui_sha = next.manifest["files"]["interface.pui"]["sha256"].as_str();
    if old_ui_sha != next_ui_sha || (old_ui_sha.is_some() && old.project.ui != next.project.ui) {
        if let Some(digest) = next_ui_sha {
            let limit = if next_native {
                interface::package::NATIVE_MAX_PACKAGE_BYTES
            } else {
                interface::package::MAX_PACKAGE_BYTES
            };
            // A failed UI step would otherwise undo earlier program/scene steps.
            if next.manifest["files"]["interface.pui"]["bytes"].as_u64().is_some_and(|n| n > limit as u64) {
                restart_required = true;
                issues.push(json!({
                    "domain": "ui",
                    "code": "ui_too_large",
                    "id": "interface.pui",
                    "message": format!("UI package exceeds {} MiB", limit >> 20),
                }));
            }
            let rel = next.manifest["files"]["interface.pui"]["path"]
                .as_str()
                .unwrap_or("interface.pui");
            steps.push(PlannedStep::UiSwap {
                digest: digest.to_string(),
                path: rel.to_string(),
            });
        } else if old_ui_sha.is_some() {
            restart_required = true;
            issues.push(json!({
                "domain": "ui",
                "code": "ui_removed",
                "id": "interface.pui",
                "message": "Target build omits portable interface.pui; restart required",
            }));
        }
    }

    // 5. Validate optional live runtime parameter writes up front.
    let mut validated = serde_json::Map::new();
    if let Some(raw) = params_arg {
        let Some(map) = raw.as_object() else {
            issues.push(json!({
                "domain": "params",
                "code": "invalid_params",
                "message": "params must be a JSON object",
            }));
            return Ok(UpdatePlan {
                from_build: from_build.into(),
                build: build.into(),
                from_revision: old.revision.clone(),
                revision: next.revision.clone(),
                compatible: false,
                restart_required,
                steps,
                issues,
                warnings,
                virtual_texture,
                reused_files,
                rebuilt_files,
                reused_bytes,
                rebuilt_bytes,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        };
        if !map.is_empty() {
            for (k, v) in map {
                match declaration(next, k).or_else(|| declaration(old, k)) {
                    None => issues.push(json!({
                        "domain": "params",
                        "code": "unknown_param",
                        "id": k,
                        "message": format!("unknown runtime parameter {k:?}"),
                    })),
                    Some(spec) if !spec.allows(ParamSource::Host) => issues.push(json!({
                        "domain": "params",
                        "code": "writer_denied",
                        "id": k,
                        "message": format!("host writer not allowed for parameter {k:?}"),
                    })),
                    Some(spec) => match spec.parse_value(k, v) {
                        Ok(parsed) => {
                            validated.insert(k.clone(), parsed.to_json());
                        }
                        Err(why) => issues.push(json!({
                            "domain": "params",
                            "code": "invalid_param_value",
                            "id": k,
                            "message": why,
                        })),
                    },
                }
            }
        }
    }
    let clear_preview = clear_arg
        .map(|raw| cleared_previews(raw, preview_params, params_arg, old, next, &mut issues))
        .unwrap_or_default();
    if issues.iter().all(|i| i["domain"] != "params") {
        // The player reports and writes only parameters that its running build
        // declares. Write those that `next` removes while it still can, so the
        // rollback keeps the values they had. They go with their parameter.
        let (kept, removed): (Vec<_>, Vec<_>) =
            clear_preview.into_iter().partition(|name| declaration(next, name).is_some());
        let (values, leaving): (serde_json::Map<_, _>, serde_json::Map<_, _>) =
            validated.into_iter().partition(|(name, _)| declaration(next, name).is_some());
        for name in leaving.keys() {
            warnings.push(json!({
                "domain": "params",
                "code": "param_removed",
                "id": name,
                "message": format!("The new build does not declare runtime parameter {name:?}, so its value goes with it"),
            }));
        }
        if !leaving.is_empty() || !removed.is_empty() {
            steps.insert(
                0,
                PlannedStep::ParamSwap {
                    values: leaving,
                    preview: preview_params,
                    clear_preview: removed,
                },
            );
        }
        if !values.is_empty() || !kept.is_empty() {
            steps.push(PlannedStep::ParamSwap {
                values,
                preview: preview_params,
                clear_preview: kept,
            });
        }
    }

    let compatible = issues.is_empty();
    Ok(UpdatePlan {
        from_build: from_build.into(),
        build: build.into(),
        from_revision: old.revision.clone(),
        revision: next.revision.clone(),
        compatible,
        restart_required,
        steps,
        issues,
        warnings,
        virtual_texture,
        reused_files,
        rebuilt_files,
        reused_bytes,
        rebuilt_bytes,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[derive(Debug)]
pub(super) struct AppliedStep {
    pub index: usize,
    pub kind: &'static str,
    pub result: Value,
}

#[derive(Debug)]
pub(super) struct RollbackFailure {
    pub failed_index: usize,
    pub failed_kind: &'static str,
    pub error: String,
    pub applied_before_failure: Vec<Value>,
    pub recovery: Vec<Value>,
    pub recovered: bool,
}

/// Apply each planned step in order. If step `k` fails after steps `0..k`
/// succeeded, roll back steps `(0..k).rev()` in reverse order and return a
/// structured recovery report.
pub(super) fn execute_steps<A, R>(
    steps: &[PlannedStep],
    mut apply: A,
    mut rollback: R,
) -> std::result::Result<Vec<AppliedStep>, RollbackFailure>
where
    A: FnMut(usize, &PlannedStep) -> Result<Value>,
    R: FnMut(usize, &PlannedStep, &Value) -> Result<Value>,
{
    let mut done: Vec<(usize, &PlannedStep, Value)> = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        match apply(idx, step) {
            Ok(result) => done.push((idx, step, result)),
            Err(err) => {
                let mut recovery = Vec::new();
                let mut all_ok = true;
                for (prev_idx, prev_step, prev_res) in done.iter().rev() {
                    match rollback(*prev_idx, prev_step, prev_res) {
                        Ok(rb_res) => recovery.push(json!({
                            "index": prev_idx,
                            "kind": prev_step.kind(),
                            "rolledBack": true,
                            "result": rb_res,
                        })),
                        Err(rb_err) => {
                            all_ok = false;
                            recovery.push(json!({
                                "index": prev_idx,
                                "kind": prev_step.kind(),
                                "rolledBack": false,
                                "error": rb_err.to_string(),
                            }));
                        }
                    }
                }
                let applied_before_failure = done
                    .into_iter()
                    .map(|(i, s, r)| json!({"index": i, "kind": s.kind(), "result": r}))
                    .collect();
                return Err(RollbackFailure {
                    failed_index: idx,
                    failed_kind: step.kind(),
                    error: err.to_string(),
                    applied_before_failure,
                    recovery,
                    recovered: all_ok,
                });
            }
        }
    }
    Ok(done
        .into_iter()
        .map(|(index, step, result)| AppliedStep {
            index,
            kind: step.kind(),
            result,
        })
        .collect())
}

fn step_args(base: &Value, key: String) -> Value {
    let mut out = json!({
        "attachment": base["attachment"],
        "requestKey": key,
    });
    if let Some(t) = base.get("expectedTick") {
        out["expectedTick"] = t.clone();
    }
    out
}

/// Whether each number stands for the same page in both builds. A page has its contents for a
/// name, so two models that change places leave all files as they are, and only the list of
/// `scenery.json` tells. What can't be read counts as changed.
fn same_pages(old: &Snapshot, from_build: &str, next: &Snapshot, build: &str) -> bool {
    const LIST: &str = "scenery.json";
    let entry = |s: &Snapshot| s.manifest["files"][LIST].clone();
    if entry(old)["sha256"] == entry(next)["sha256"] {
        return true;
    }
    let pages = |s: &Snapshot, build: &str| {
        let path = resolve_manifest_file(s, build, LIST).ok()?;
        art::scene::Manifest::listed(&pack::read_logical(path.parent()?, LIST, Some(&entry(s))).ok()?)
    };
    pages(old, from_build).is_some_and(|list| pages(next, build) == Some(list))
}

fn resolve_manifest_file(snap: &Snapshot, build: &str, name: &str) -> Result<PathBuf> {
    // A draft has its world, and the rest is in the finished build that it stands on.
    if let Some(base) = snap.manifest.opt("base").filter(|_| name != "world.json") {
        let engine = snap.path.ancestors().nth(2).context("misplaced draft")?;
        return project::local(engine, &format!("builds/{base}/app-{base}/{name}"));
    }
    if let Some(rel) = snap.manifest["files"][name]["path"].as_str() {
        return project::local(&snap.path, rel);
    }
    let web_rel = format!("app-{build}/{name}");
    if let Ok(web_path) = project::local(&snap.path, &web_rel)
        && web_path.is_file()
    {
        return Ok(web_path);
    }
    project::local(&snap.path, name)
}

fn ui_payload(snap: &Snapshot, build: &str) -> Result<Value> {
    let asset = &snap.manifest["files"]["interface.pui"];
    let path = resolve_manifest_file(snap, build, "interface.pui")?;
    ensure!(
        pack::sha(&fs::read(&path)?) == asset["sha256"],
        "replacement UI differs from build manifest"
    );
    Ok(json!({"path": path, "digest": asset["sha256"], "sourceBuild": build, "sourceRevision": snap.revision}))
}

fn program_payload(
    from: &Snapshot,
    from_build: &str,
    to: &Snapshot,
    to_build: &str,
    expected: Option<u32>,
) -> Result<Value> {
    let world_path = resolve_manifest_file(to, to_build, "world.json")?;
    let world_sha = to.manifest["files"]["world.json"]["sha256"]
        .as_str()
        .context("missing world seal")?;
    let code_path = resolve_manifest_file(to, to_build, "orders.psbc")?;
    let code_sha = to.manifest["files"]["orders.psbc"]["sha256"]
        .as_str()
        .context("missing orders.psbc seal")?;
    Ok(json!({
        "fromBuild": from_build,
        "programBuild": to_build,
        "fromRevision": from.revision,
        "programRevision": to.revision,
        "expectedTick": expected,
        "world": world_path,
        "worldSha256": world_sha,
        "code": code_path,
        "codeSha256": code_sha,
    }))
}

fn declaration<'a>(snap: &'a Snapshot, name: &str) -> Option<&'a world::ParamSpec> {
    snap.project.game.play.as_ref()?.params.get(name)
}

/// Check the previews an update asks to drop. Undoing an update that added a
/// parameter names one that only the running build declares, so either build
/// may declare it. The player drops every preview for an empty name, which no
/// project can declare.
fn cleared_previews(
    raw: &Value,
    preview: bool,
    params: Option<&Value>,
    old: &Snapshot,
    next: &Snapshot,
    issues: &mut Vec<Value>,
) -> Vec<String> {
    let names = raw.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut issue = |code: &str, id: &Value, message: String| {
        issues.push(json!({"domain": "params", "code": code, "id": id, "message": message}));
    };
    if !names.is_empty() && !preview {
        issue("clear_requires_preview", &Value::Null, "clearPreview requires preview: true".into());
    }
    let mut out = Vec::new();
    for value in names {
        match value.as_str() {
            Some(name) if declaration(old, name).or(declaration(next, name)).is_none() => {
                issue("unknown_param", value, format!("unknown runtime parameter {name:?}"));
            }
            Some(name) if params.is_some_and(|p| p.get(name).is_some()) => {
                issue("param_conflict", value, format!("{name:?} is in both params and clearPreview"));
            }
            Some(name) => out.push(name.to_string()),
            None => issue("invalid_params", value, "clearPreview must list parameter names".into()),
        }
    }
    out
}

/// Build the rollback payload for a `ParamSwap` step, filtering out keys that
/// should be cleared from preview rather than re-written as preview values.
pub(super) fn param_rollback_payload(applied_res: &Value, preview: bool) -> Value {
    let clear: Vec<String> = applied_res
        .get("clearPreview")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let clear_set: BTreeSet<&str> = clear.iter().map(String::as_str).collect();
    let mut prior = serde_json::Map::new();
    if let Some(map) = applied_res.get("rollback").and_then(Value::as_object) {
        for (k, v) in map {
            if !(preview && clear_set.contains(k.as_str())) {
                prior.insert(k.clone(), v.clone());
            }
        }
    }
    json!({"values": prior, "preview": preview, "clearPreview": clear})
}

/// Arguments that undo a completed update when sent back to `runtime.apply`
/// with a new request key. That call plans the reverse from the two builds, so
/// virtual pages are found again there and need no field of their own.
fn rollback_arguments(
    plan: &UpdatePlan,
    attachment: &str,
    keep_collider: bool,
    preview: bool,
    applied: &[AppliedStep],
) -> Value {
    let mut out = json!({
        "attachment": attachment,
        "fromBuild": plan.build,
        "build": plan.from_build,
        "keepCollider": keep_collider,
    });
    if applied.iter().any(|item| item.kind == "sceneSwap") {
        out["poseMode"] = json!("preserve");
    }
    // Parameters that the new build removes have a step of their own.
    let mut clear = Vec::new();
    for item in applied.iter().filter(|item| item.kind == "paramSwap") {
        let step = param_rollback_payload(&item.result, preview);
        for (name, value) in step["values"].as_object().into_iter().flatten() {
            out["params"][name] = value.clone();
        }
        clear.extend(step["clearPreview"].as_array().into_iter().flatten().cloned());
        out["preview"] = json!(preview);
    }
    if !clear.is_empty() {
        out["clearPreview"] = json!(clear);
    }
    out
}

pub(super) fn preflight(db: &Db, a: &Value) -> Result<Value> {
    let from = a.text("fromBuild")?;
    let build = a.text("build")?;
    let old = Snapshot::read(db, from)?;
    let next = Snapshot::next(db, build, &old)?;
    let pose_mode = a.opt("poseMode").unwrap_or("preserve");
    let plan = plan_between_with_pose(
        &db.root,
        from,
        build,
        &old,
        &next,
        a.flag("keepCollider"),
        a.get("params"),
        a.flag("preview"),
        a.get("clearPreview"),
        pose_mode,
    )?;
    Ok(plan.to_json())
}

pub(super) fn apply(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    s.require("execute")?;
    let key = store::request(a)?;
    if let Some(existing) = store::receipt(&db.sql, &s.actor, "runtime.apply", key, a)? {
        return Ok(existing);
    }
    let attachment = a.text("attachment")?;
    let (host, access) = associated(db, s, attachment)?;
    if access != "control" || !host.controls {
        return fault(
            "runtime_read_only",
            "Updating a running development game requires an opted-in control attachment",
            json!({}),
        );
    }
    let from = a.text("fromBuild")?;
    let build = a.text("build")?;
    let old = Snapshot::read(db, from)?;
    let next = Snapshot::next(db, build, &old)?;
    super::build::checked(db, &host.instance, build)?;
    let keep = a.flag("keepCollider");
    let preview = a.flag("preview");
    let pose_mode = a.opt("poseMode").unwrap_or("preserve");
    let expected = a
        .get("expectedTick")
        .map(|_| a.int("expectedTick", 0))
        .transpose()?;
    let started = Instant::now();
    let plan = plan_between_with_pose(
        &db.root,
        from,
        build,
        &old,
        &next,
        keep,
        a.get("params"),
        preview,
        a.get("clearPreview"),
        pose_mode,
    )?;
    if !plan.compatible {
        return fault(
            "incompatible_live_update",
            "The running development game was left unchanged. Inspect issues or restart with the new build",
            plan.to_json(),
        );
    }
    if plan.steps.is_empty() {
        return store::once(&db.sql, &s.actor, "runtime.apply", a, |sql| {
            let mut out = plan.to_json();
            out["instance"] = json!(host.instance);
            out["unchanged"] = json!(true);
            out["applied"] = json!([]);
            out["audit"] = json!(store::event(sql, "runtime.apply", &s.actor, &out)?);
            Ok(out)
        });
    }

    let vt_forward = plan.virtual_texture.route_meta(false);
    let vt_rollback = plan.virtual_texture.route_meta(true);

    // Calls from separate clients can interleave between consumers. A
    // dependent write or compensation must still own the last successful
    // change, even when a different client only changed parameters.
    let apply_group = store::request_hash(a);
    let outcome = execute_steps(
        &plan.steps,
        |idx, step| {
            let step_a = step_args(a, format!("{key}/step-{idx}"));
            // A parameter step can precede the first content change. Every
            // remaining step must still run against the same target build.
            let expected_build = if plan.steps[..idx]
                .iter()
                .any(|prior| !matches!(prior, PlannedStep::ParamSwap { .. }))
            {
                build
            } else {
                from
            };
            let apply = |kind: &str, mut payload: Value| {
                payload["expectedBuild"] = json!(expected_build);
                payload["applyGroup"] = json!(apply_group);
                payload["continueApply"] = json!(idx > 0);
                intervene(db, s, kind, &step_a, &payload)
            };
            match step {
                PlannedStep::SceneSwap { pose_mode, .. } => {
                    let payload = json!({
                        "fromBuild": from,
                        "sceneBuild": build,
                        "fromRevision": old.revision,
                        "sceneRevision": next.revision,
                        "expectedTick": expected,
                        "poseMode": pose_mode,
                        "root": next.path,
                        "manifestSha256": next.seal,
                        "virtualTexture": vt_forward,
                    });
                    apply("sceneSwap", payload)
                }
                PlannedStep::MaterialSwap { .. } => {
                    let payload = json!({
                        "fromBuild": from,
                        "materialBuild": build,
                        "fromRevision": old.revision,
                        "materialRevision": next.revision,
                        "expectedTick": expected,
                        "root": next.path,
                        "manifestSha256": next.seal,
                        "virtualTexture": vt_forward,
                    });
                    apply("materialSwap", payload)
                }
                PlannedStep::ModelSwap { keep_collider, .. } => {
                    let payload = json!({
                        "fromBuild": from,
                        "modelBuild": build,
                        "modelRevision": next.revision,
                        "expectedTick": expected,
                        "keepCollider": keep_collider,
                        "root": next.path,
                        "manifestSha256": next.seal,
                        "virtualTexture": vt_forward,
                    });
                    apply("modelSwap", payload)
                }
                PlannedStep::ProgramSwap { .. } => {
                    let payload = program_payload(&old, from, &next, build, expected)?;
                    apply("programSwap", payload)
                }
                PlannedStep::UiSwap { .. } => {
                    let payload = ui_payload(&next, build)?;
                    apply("uiSwap", payload)
                }
                PlannedStep::ParamSwap { values, preview, clear_preview } => {
                    let payload = json!({"values": values, "preview": preview, "clearPreview": clear_preview});
                    apply("paramSwap", payload)
                }
            }
        },
        |idx, step, applied_res| {
            let rb_a = step_args(a, format!("{key}/rollback-{idx}"));
            let undo = |kind: &str, mut payload: Value| {
                payload["applyGroup"] = json!(apply_group);
                payload["continueApply"] = json!(true);
                intervene(db, s, kind, &rb_a, &payload)
            };
            match step {
                PlannedStep::SceneSwap { .. } => {
                    let payload = json!({
                        "fromBuild": build,
                        "sceneBuild": from,
                        "fromRevision": next.revision,
                        "sceneRevision": old.revision,
                        "expectedTick": Value::Null,
                        "poseMode": "preserve",
                        "root": old.path,
                        "manifestSha256": old.seal,
                        "virtualTexture": vt_rollback,
                    });
                    undo("sceneSwap", payload)
                }
                PlannedStep::MaterialSwap { .. } => {
                    let payload = json!({
                        "fromBuild": build,
                        "materialBuild": from,
                        "fromRevision": next.revision,
                        "materialRevision": old.revision,
                        "expectedTick": Value::Null,
                        "root": old.path,
                        "manifestSha256": old.seal,
                        "virtualTexture": vt_rollback,
                    });
                    undo("materialSwap", payload)
                }
                PlannedStep::ModelSwap { keep_collider, .. } => {
                    let payload = json!({
                        "fromBuild": build,
                        "modelBuild": from,
                        "modelRevision": old.revision,
                        "expectedTick": Value::Null,
                        "keepCollider": keep_collider,
                        "root": old.path,
                        "manifestSha256": old.seal,
                        "virtualTexture": vt_rollback,
                    });
                    undo("modelSwap", payload)
                }
                PlannedStep::ProgramSwap { .. } => {
                    let payload = program_payload(&next, build, &old, from, None)?;
                    undo("programSwap", payload)
                }
                PlannedStep::UiSwap { .. } => {
                    let payload = ui_payload(&old, from)?;
                    undo("uiSwap", payload)
                }
                PlannedStep::ParamSwap { preview, .. } => {
                    let payload = param_rollback_payload(applied_res, *preview);
                    undo("paramSwap", payload)
                }
            }
        },
    );

    match outcome {
        Err(fail) => {
            let detail = json!({
                "instance": host.instance,
                "fromBuild": from,
                "build": build,
                "failedIndex": fail.failed_index,
                "failedStep": fail.failed_kind,
                "error": fail.error,
                "appliedBeforeFailure": fail.applied_before_failure,
                "recovery": fail.recovery,
                "recovered": fail.recovered,
                "elapsedMs": started.elapsed().as_millis() as u64,
            });
            store::event(&db.sql, "runtime.apply.rolled_back", &s.actor, &detail)?;
            fault(
                "live_update_rolled_back",
                if fail.recovered {
                    "Live update failed on a later consumer and rolled back all earlier swaps"
                } else {
                    "Live update failed and partial rollback encountered errors; inspect recovery or restart"
                },
                detail,
            )
        }
        Ok(applied) => {
            let applied_json: Vec<Value> = applied
                .iter()
                .map(|item| {
                    json!({
                        "index": item.index,
                        "kind": item.kind,
                        "result": item.result,
                    })
                })
                .collect();
            let rollback = rollback_arguments(&plan, attachment, keep, preview, &applied);
            let mut out = plan.to_json();
            out["instance"] = json!(host.instance);
            out["unchanged"] = json!(false);
            out["applied"] = json!(applied_json);
            out["rollback"] = rollback;
            out["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
            store::once(&db.sql, &s.actor, "runtime.apply", a, |sql| {
                out["audit"] = json!(store::event(
                    sql,
                    "runtime.apply",
                    &s.actor,
                    &crate::error::small(&out),
                )?);
                Ok(out)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = store::token(&rusqlite::Connection::open_in_memory().unwrap(), tag).unwrap();
            let dir = std::env::temp_dir().join(id);
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn snapshot_for(p: world::Project, build: &str, rev: &str, ui_sha: &str, prog_sha: &str) -> Snapshot {
        Snapshot {
            path: PathBuf::from("/tmp/unused"),
            seal: format!("seal-{build}"),
            revision: rev.into(),
            project: p,
            manifest: json!({
                "build": build,
                "files": {
                    "player_bg.wasm": {"sha256": prog_sha, "bytes": 1000},
                    "player.js": {"sha256": prog_sha, "bytes": 200},
                    "runtime.mjs": {"sha256": prog_sha, "bytes": 300},
                    "orders.psbc": {"sha256": prog_sha, "bytes": 400},
                    "interface.pui": {"sha256": ui_sha, "path": format!("app-{build}/interface.pui"), "bytes": 500},
                }
            }),
        }
    }

    #[test]
    fn ui_swap_limit_matches_the_target_package_budget() {
        let project = project::template("blank").unwrap();
        let mut old = snapshot_for(project.clone(), "b1", "r1", "old", "prog");
        let mut next = snapshot_for(project, "b2", "r2", "new", "prog");
        for (kind, limit) in [
            ("web", interface::package::MAX_PACKAGE_BYTES),
            ("local-native", interface::package::NATIVE_MAX_PACKAGE_BYTES),
        ] {
            old.manifest["kind"] = json!(kind);
            next.manifest["kind"] = json!(kind);
            for bytes in [69 << 20, limit, limit + 1] {
                next.manifest["files"]["interface.pui"]["bytes"] = json!(bytes);
                let plan = plan_between(std::path::Path::new("."), "b1", "b2", &old, &next, false, None, false).unwrap();
                assert_eq!(plan.compatible, bytes <= limit, "{:?}", plan.issues);
                assert_eq!(plan.restart_required, bytes > limit);
                assert_eq!(plan.issues.iter().any(|x| x["code"] == "ui_too_large"), bytes > limit);
            }
        }
    }

    #[test]
    fn preflight_decomposes_ui_and_params_and_blocks_program_changes() {
        let mut p1 = project::template("blank").unwrap();
        p1.game.play.as_mut().unwrap().params.insert(
            "beacon.intensity".into(),
            serde_json::from_value(json!({"type":"number","default":1.0,"min":0.0,"max":10.0})).unwrap(),
        );
        let mut p2 = p1.clone();
        p2.ui = json!({"jsx": "function view(){return <screen/>}", "css": ""});

        let s1 = snapshot_for(p1, "b1", "r1", "ui-aaa", "prog-1");
        let s2 = snapshot_for(p2.clone(), "b2", "r2", "ui-bbb", "prog-1");
        let plan = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            Some(&json!({"beacon.intensity": 3.5})),
            true,
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].kind(), "uiSwap");
        assert_eq!(plan.steps[1].kind(), "paramSwap");
        assert_eq!(plan.reused_files, 4);
        assert_eq!(plan.rebuilt_files, 1);

        // Undoing a first preview sets no value and only drops the preview.
        let result = json!({"rollback": {"beacon.intensity": 1.0}, "clearPreview": ["beacon.intensity"]});
        let applied = [AppliedStep { index: 1, kind: "paramSwap", result }];
        let mut undo = rollback_arguments(&plan, "a1", false, true, &applied);
        assert_eq!(undo["clearPreview"], json!(["beacon.intensity"]));
        assert!(undo.get("params").is_none());
        undo["session"] = json!("s1");
        undo["requestKey"] = json!("undo");
        crate::registry::get("runtime.apply").unwrap().validate(&undo).unwrap();
        let clear = |names: Value, params: Option<&Value>, preview: bool| {
            plan_between_with_pose(
                std::path::Path::new("."),
                "b2",
                "b1",
                &s2,
                &s1,
                false,
                params,
                preview,
                Some(&names),
                "preserve",
            )
            .unwrap()
        };
        let back = clear(undo["clearPreview"].clone(), undo.get("params"), true);
        assert!(back.compatible, "issues: {:?}", back.issues);
        assert_eq!(
            back.steps.last().unwrap().summary(),
            json!({"kind": "paramSwap", "keys": [], "preview": true, "clearPreview": ["beacon.intensity"]})
        );
        // Undoing an update that added the parameter drops its preview while the
        // running build still declares it, and keeps the value for a redo.
        let mut bare = s1.project.clone();
        bare.game.play.as_mut().unwrap().params.clear();
        let s0 = snapshot_for(bare, "b0", "r0", "ui-ccc", "prog-1");
        let glow = json!(["beacon.intensity"]);
        let removal = plan_between_with_pose(
            std::path::Path::new("."),
            "b2",
            "b0",
            &s2,
            &s0,
            false,
            None,
            true,
            Some(&glow),
            "preserve",
        )
        .unwrap();
        assert!(removal.compatible, "issues: {:?}", removal.issues);
        assert_eq!(removal.steps[0].summary()["clearPreview"], glow);
        assert_eq!(removal.steps.iter().filter(|step| step.kind() == "paramSwap").count(), 1);
        let applied = [
            json!({"rollback": {"beacon.intensity": 3.5}, "clearPreview": []}),
            json!({"rollback": {"a": 1.0, "b": 2.0}, "clearPreview": ["a"]}),
        ]
        .map(|result| AppliedStep { index: 0, kind: "paramSwap", result });
        let redo = rollback_arguments(&removal, "a1", false, true, &applied);
        assert_eq!(redo["params"], json!({"beacon.intensity": 3.5, "b": 2.0}));
        assert_eq!(redo["clearPreview"], json!(["a"]));
        // A value set without a preview is put back the same way.
        let between = |from: &Snapshot, to: &Snapshot, args: &Value| {
            plan_between_with_pose(
                std::path::Path::new("."),
                "from",
                "to",
                from,
                to,
                false,
                args.get("params"),
                false,
                args.get("clearPreview"),
                "preserve",
            )
            .unwrap()
        };
        let set = json!({"params": {"beacon.intensity": 3.5}});
        let add = between(&s0, &s2, &set);
        assert!(add.compatible, "issues: {:?}", add.issues);
        assert_eq!(add.steps.last().unwrap().summary()["keys"], json!(["beacon.intensity"]));
        let result = json!({"rollback": {"beacon.intensity": 1.0}, "clearPreview": []});
        let applied = [AppliedStep { index: 0, kind: "paramSwap", result }];
        let undo = rollback_arguments(&add, "a1", false, false, &applied);
        let removal = between(&s2, &s0, &undo);
        assert!(removal.compatible, "issues: {:?}", removal.issues);
        assert_eq!(removal.steps[0].summary()["keys"], json!(["beacon.intensity"]));
        assert_eq!(removal.steps.iter().filter(|step| step.kind() == "paramSwap").count(), 1);
        assert_eq!(removal.warnings.last().unwrap()["code"], "param_removed");
        let result = json!({"rollback": {"beacon.intensity": 3.5}, "clearPreview": []});
        let applied = [AppliedStep { index: 0, kind: "paramSwap", result }];
        let redo = rollback_arguments(&removal, "a1", false, false, &applied);
        assert_eq!(redo["params"], set["params"]);
        // The old declaration still checks it. A name neither build knows is refused.
        for (args, code) in [
            (json!({"params": {"beacon.intensity": 99.0}}), "invalid_param_value"),
            (json!({"params": {"missing": 1.0}}), "unknown_param"),
        ] {
            let bad = between(&s2, &s0, &args);
            assert_eq!(bad.issues[0]["code"], code);
            assert!(bad.steps.iter().all(|step| step.kind() != "paramSwap"));
        }
        // An empty name would drop every preview in the player.
        for (names, params, preview, code) in [
            (json!([""]), None, true, "unknown_param"),
            (json!([3]), None, true, "invalid_params"),
            (json!(["beacon.intensity"]), None, false, "clear_requires_preview"),
            (json!(["beacon.intensity"]), Some(json!({"beacon.intensity": 2.0})), true, "param_conflict"),
        ] {
            let bad = clear(names, params.as_ref(), preview);
            assert!(!bad.compatible);
            assert_eq!(bad.issues[0]["code"], code);
            assert!(bad.steps.iter().all(|step| step.kind() != "paramSwap"));
        }

        // Out-of-range param fails preflight cleanly before any live write.
        let bad_param = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            Some(&json!({"beacon.intensity": 99.0})),
            false,
        )
        .unwrap();
        assert!(!bad_param.compatible);
        assert!(!bad_param.restart_required);

        // Program/orders.psbc change flags restartRequired.
        let s3 = snapshot_for(p2, "b3", "r3", "ui-bbb", "prog-2");
        let restart = plan_between(
            std::path::Path::new("."),
            "b1",
            "b3",
            &s1,
            &s3,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(!restart.compatible);
        assert!(restart.restart_required);
    }

    #[test]
    fn execute_steps_rolls_back_prior_consumers_in_reverse_order_on_failure() {
        let steps = vec![
            PlannedStep::ModelSwap {
                changed: vec![json!({"id": "bunker"})],
                keep_collider: false,
            },
            PlannedStep::UiSwap {
                digest: "d2".into(),
                path: "app-b2/interface.pui".into(),
            },
            PlannedStep::ParamSwap {
                values: json!({"beacon.intensity": 2.0}).as_object().unwrap().clone(),
                preview: true,
                clear_preview: Vec::new(),
            },
        ];

        // Force step 2 (paramSwap) to fail after modelSwap and uiSwap both succeeded.
        let live_state = std::cell::RefCell::new(vec![
            "model:v1".to_string(),
            "ui:v1".to_string(),
            "param:v1".to_string(),
        ]);
        let mut rollback_order = Vec::new();
        let err = execute_steps(
            &steps,
            |idx, step| match idx {
                0 => {
                    live_state.borrow_mut()[0] = "model:v2".into();
                    Ok(json!({"swapped": step.kind()}))
                }
                1 => {
                    live_state.borrow_mut()[1] = "ui:v2".into();
                    Ok(json!({"swapped": step.kind()}))
                }
                _ => bail!("simulated third consumer failure"),
            },
            |idx, step, _| {
                rollback_order.push((idx, step.kind()));
                live_state.borrow_mut()[idx] = match idx {
                    0 => "model:v1".into(),
                    1 => "ui:v1".into(),
                    _ => unreachable!(),
                };
                Ok(json!({"restored": step.kind()}))
            },
        )
        .unwrap_err();

        assert_eq!(err.failed_index, 2);
        assert_eq!(err.failed_kind, "paramSwap");
        assert!(err.recovered);
        assert_eq!(rollback_order, vec![(1, "uiSwap"), (0, "modelSwap")]);
        assert_eq!(
            *live_state.borrow(),
            vec!["model:v1", "ui:v1", "param:v1"]
        );
    }

    #[test]
    fn preflight_plans_scene_swap_and_program_swap_without_restart() {
        let p1 = project::template("blank").unwrap();
        let mut p2 = p1.clone();
        p2.scene.entities.push(serde_json::from_value(json!({
            "id": "cube_blue",
            "name": "Blue Cube",
            "components": {
                "Transform": {"translation": [1, 0, 0]},
                "Prop": {"kind": "box", "tint": "#2266ff", "size": [1, 1, 1]}
            }
        })).unwrap());
        let mut s1 = snapshot_for(p1, "b1", "r1", "ui-1", "prog-1");
        let mut s2 = snapshot_for(p2, "b2", "r2", "ui-1", "prog-1");
        s1.manifest["renderer"] = json!("spatial");
        s2.manifest["renderer"] = json!("spatial");
        // Only orders.psbc changed (same player_bg.wasm / player.js / runtime.mjs).
        s2.manifest["files"]["orders.psbc"]["sha256"] = json!("code-2");

        let plan = plan_between_with_pose(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            None,
            false,
            None,
            "bakeSettled",
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        let kinds: Vec<_> = plan.steps.iter().map(PlannedStep::kind).collect();
        assert_eq!(kinds, vec!["sceneSwap", "programSwap"]);
    }

    #[test]
    fn native_manifest_live_update_does_not_require_restart_without_wasm_files() {
        let p1 = project::template("blank").unwrap();
        let mut p2 = p1.clone();
        p2.ui = json!({"jsx": "function view(){return <screen/>}", "css": ""});

        let native_snap = |p: world::Project, build: &str, rev: &str, code_sha: &str, ui_sha: &str| Snapshot {
            path: PathBuf::from("/tmp/unused"),
            seal: format!("seal-{build}"),
            revision: rev.into(),
            project: p,
            manifest: json!({
                "schema": 1,
                "kind": "local-native",
                "build": build,
                "files": {
                    "world.json": {"sha256": "w1", "bytes": 100},
                    "orders.psbc": {"sha256": code_sha, "bytes": 200},
                    "scenery.json": {"sha256": "s1", "bytes": 50},
                    "scenery/foundation.mesh": {"sha256": "f1", "bytes": 300},
                    // Native manifests omit `path` and Wasm/JS files.
                    "interface.pui": {"sha256": ui_sha, "bytes": 400},
                }
            }),
        };

        let s1 = native_snap(p1.clone(), "b1", "r1", "code-1", "ui-1");
        let s2 = native_snap(p2.clone(), "b2", "r2", "code-2", "ui-2");
        let plan = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        let kinds: Vec<_> = plan.steps.iter().map(PlannedStep::kind).collect();
        assert_eq!(kinds, vec!["programSwap", "uiSwap"]);

        // Mixing web and local-native targets still requires a restart.
        let web_snap = snapshot_for(p1, "b0", "r0", "ui-1", "code-1");
        let mixed = plan_between(
            std::path::Path::new("."),
            "b0",
            "b1",
            &web_snap,
            &s1,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(!mixed.compatible);
        assert!(mixed.restart_required);
    }

    /// Give a snapshot the `scenery.json` that its manifest names.
    fn with_scenery(s: &mut Snapshot, dir: &TempDir, scenery: &Value) {
        s.path = dir.0.join(s.manifest["build"].as_str().unwrap());
        fs::create_dir_all(&s.path).unwrap();
        let bytes = serde_json::to_vec(scenery).unwrap();
        fs::write(s.path.join("scenery.json"), &bytes).unwrap();
        s.manifest["files"]["scenery.json"] = json!({"sha256": pack::sha(&bytes), "bytes": bytes.len(), "path": "scenery.json"});
    }

    #[test]
    fn two_models_that_change_places_are_a_model_swap() {
        let dir = TempDir::new("live-pages");
        let p = project::template("blank").unwrap();
        // The same files in both builds. Only the list says which model has which.
        let built = |build: &str, pages: [&str; 2], roughness: f32| {
            let mut s = snapshot_for(p.clone(), build, "r1", "ui-1", "prog-1");
            for name in ["foundation", "aa", "bb"] {
                s.manifest["files"][format!("scenery/{name}.mesh")] = json!({"sha256": name, "bytes": 90});
            }
            with_scenery(&mut s, &dir, &json!({
                "pages": [{"id": 0, "digest": "f"}, {"id": 32, "digest": pages[0]}, {"id": 33, "digest": pages[1]}],
                "materials": [{"roughness": roughness}],
            }));
            s
        };
        let kinds = |a: &Snapshot, b: &Snapshot| {
            let plan = plan_between(std::path::Path::new("."), "b1", "b2", a, b, false, None, false).unwrap();
            plan.steps.iter().map(PlannedStep::kind).collect::<Vec<_>>()
        };
        let first = built("b1", ["aa", "bb"], 0.5);
        assert_eq!(kinds(&first, &built("b2", ["bb", "aa"], 0.5)), ["modelSwap"]);
        assert_eq!(kinds(&first, &built("b3", ["aa", "bb"], 0.7)), ["materialSwap"]);
        assert!(kinds(&first, &built("b4", ["aa", "bb"], 0.5)).is_empty());
    }

    #[test]
    fn virtual_texture_page_validation_routing_and_transition_planning() {
        let dir = TempDir::new("live-textures");
        let [plain, tiled] = [json!({"materials": []}), json!({"materials": [{"slot": 3}]})];
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let sha_c = "c".repeat(64);

        let p = project::template("blank").unwrap();
        let mut s_512 = snapshot_for(p.clone(), "b1", "r1", "ui-1", "prog-1");
        with_scenery(&mut s_512, &dir, &plain);
        s_512.manifest["files"]["scenery/foundation.mesh"] = json!({"sha256": sha_a, "bytes": 500});

        let mut s_4k_v1 = snapshot_for(p.clone(), "b2", "r2", "ui-1", "prog-1");
        with_scenery(&mut s_4k_v1, &dir, &tiled);
        s_4k_v1.manifest["files"]["scenery/foundation.mesh"] = json!({"sha256": sha_a, "bytes": 500});
        s_4k_v1.manifest["files"]["materials/3-v0-0-0.mat"] =
            json!({"sha256": sha_a, "bytes": 4096, "path": "app-b2/materials/3-v0-0-0.mat"});
        s_4k_v1.manifest["files"]["materials/3-v1-0-0.mat"] =
            json!({"sha256": sha_b, "bytes": 2048, "path": "app-b2/materials/3-v1-0-0.mat"});

        // 1. 512 -> 4096 admits virtual pages via MaterialSwap without restart.
        let admit = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s_512,
            &s_4k_v1,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(admit.compatible, "issues: {:?}", admit.issues);
        assert!(!admit.restart_required);
        assert_eq!(admit.steps.iter().map(PlannedStep::kind).collect::<Vec<_>>(), vec!["materialSwap"]);
        assert!(admit.virtual_texture.admits_virtual);
        assert!(!admit.virtual_texture.drops_virtual);
        assert!(admit.virtual_texture.cache_reset_required);
        assert_eq!(admit.virtual_texture.added, 2);
        assert_eq!(admit.to_json()["virtualTexture"]["nextPages"], json!(2));
        // The returned rollback is a complete call once the caller adds its own
        // session and a new request key.
        let applied = [AppliedStep { index: 0, kind: "materialSwap", result: json!({}) }];
        let mut undo = rollback_arguments(&admit, "a1", false, false, &applied);
        assert_eq!(
            undo,
            json!({"attachment": "a1", "fromBuild": "b2", "build": "b1", "keepCollider": false})
        );
        undo["session"] = json!("s1");
        undo["requestKey"] = json!("undo");
        crate::registry::get("runtime.apply").unwrap().validate(&undo).unwrap();

        // 2. 4096 v1 -> 4096 v2 modifies slot 3 page -> detects slot collision & cache reset.
        let mut s_4k_v2 = snapshot_for(p.clone(), "b3", "r3", "ui-1", "prog-1");
        with_scenery(&mut s_4k_v2, &dir, &tiled);
        s_4k_v2.manifest["files"]["scenery/foundation.mesh"] = json!({"sha256": sha_a, "bytes": 500});
        s_4k_v2.manifest["files"]["materials/3-v0-0-0.mat"] =
            json!({"sha256": sha_c, "bytes": 4096, "path": "app-b3/materials/3-v0-0-0.mat"});
        s_4k_v2.manifest["files"]["materials/3-v1-0-0.mat"] =
            json!({"sha256": sha_b, "bytes": 2048, "path": "app-b3/materials/3-v1-0-0.mat"});

        let update_vt = plan_between(
            std::path::Path::new("."),
            "b2",
            "b3",
            &s_4k_v1,
            &s_4k_v2,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(update_vt.compatible, "issues: {:?}", update_vt.issues);
        assert!(!update_vt.restart_required);
        assert_eq!(update_vt.virtual_texture.modified, 1);
        assert_eq!(update_vt.virtual_texture.unchanged, 1);

        // A model with a page of its own can change without the foundation.
        let paged = |build: &str, sha: &str| {
            let mut s = snapshot_for(p.clone(), build, "r1", "ui-1", "prog-1");
            s.manifest["files"]["scenery.json"] = json!({"sha256": sha, "bytes": 120});
            s.manifest["files"]["scenery/foundation.mesh"] = json!({"sha256": sha_a, "bytes": 500});
            s.manifest["files"]["scenery/oak.mesh"] = json!({"sha256": sha, "bytes": 90});
            s
        };
        let (oak, grown) = (paged("b1", &sha_b), paged("b2", &sha_c));
        let swap = plan_between(std::path::Path::new("."), "b1", "b2", &oak, &grown, false, None, false).unwrap();
        assert_eq!(swap.steps.iter().map(PlannedStep::kind).collect::<Vec<_>>(), vec!["modelSwap"]);
        assert!(update_vt.virtual_texture.colliding_slots.contains(&3));
        assert!(update_vt.virtual_texture.cache_reset_required);
        assert_eq!(
            update_vt.steps.iter().map(PlannedStep::kind).collect::<Vec<_>>(),
            vec!["materialSwap"]
        );

        // Page resolution resolves pinned paths cleanly across both builds and rejects traversal.
        let (inv_v1, err1) = VirtualPageInventory::from_manifest(&s_4k_v1.manifest, "b2");
        let (inv_v2, err2) = VirtualPageInventory::from_manifest(&s_4k_v2.manifest, "b3");
        assert!(err1.is_empty() && err2.is_empty());
        assert_eq!(inv_v1.resolve("materials/3-v0-0-0.mat").unwrap().sha256, sha_a);
        assert_eq!(inv_v2.resolve("materials/3-v0-0-0.mat").unwrap().sha256, sha_c);
        assert!(inv_v2.resolve("../materials/3-v0-0-0.mat").is_none());

        // 3. 4096 -> 512 rollback drops virtual pages cleanly without restart.
        let drop_vt = plan_between(
            std::path::Path::new("."),
            "b2",
            "b1",
            &s_4k_v1,
            &s_512,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(drop_vt.compatible, "issues: {:?}", drop_vt.issues);
        assert!(!drop_vt.restart_required);
        assert!(drop_vt.virtual_texture.drops_virtual);
        assert_eq!(drop_vt.virtual_texture.removed, 2);
        assert_eq!(drop_vt.virtual_texture.route_meta(false)["pageCount"], json!(0));
        assert_eq!(drop_vt.virtual_texture.route_meta(true)["pageCount"], json!(2));

        // 4. Malformed virtual-page entry or mismatched build path fails preflight before apply.
        let mut s_corrupt = snapshot_for(p, "b2", "r2", "ui-1", "prog-1");
        with_scenery(&mut s_corrupt, &dir, &tiled);
        s_corrupt.manifest["files"]["scenery/foundation.mesh"] = json!({"sha256": sha_a, "bytes": 500});
        s_corrupt.manifest["files"]["materials/3-v0-0-0.mat"] =
            json!({"sha256": sha_a, "bytes": 4096, "path": "app-other/../escape.mat"});
        s_corrupt.manifest["files"]["materials/bad-v0-0.mat"] =
            json!({"sha256": sha_a, "bytes": 0});
        let corrupt = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s_512,
            &s_corrupt,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(!corrupt.compatible);
        assert!(!corrupt.restart_required);
        assert_eq!(
            corrupt
                .issues
                .iter()
                .filter(|i| i["code"] == "invalid_virtual_page")
                .count(),
            2
        );
    }

    #[test]
    fn scene_swap_default_spatial_renderer_and_absent_ui_do_not_require_restart() {
        let p1 = project::template("blank").unwrap();
        let mut p2 = p1.clone();
        p2.scene.entities.push(
            serde_json::from_value(json!({
                "id": "lamp_1",
                "name": "Lamp",
                "components": {
                    "Transform": {"translation": [0, 2, 0]},
                    "Prop": {"kind": "box", "tint": "#ffaa33", "size": [0.5, 0.5, 0.5]}
                }
            }))
            .unwrap(),
        );
        let mut s1 = snapshot_for(p1, "b1", "r1", "ui-1", "prog-1");
        let mut s2 = snapshot_for(p2, "b2", "r2", "ui-1", "prog-1");
        // Omitted renderer in s1 matches explicit "spatial" in s2.
        s2.manifest["renderer"] = json!("spatial");
        // Neither build includes interface.pui (e.g. an arcade game).
        s1.manifest["files"].as_object_mut().unwrap().remove("interface.pui");
        s2.manifest["files"].as_object_mut().unwrap().remove("interface.pui");

        let plan = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        assert_eq!(plan.steps.iter().map(PlannedStep::kind).collect::<Vec<_>>(), vec!["sceneSwap"]);
    }

    #[test]
    fn rollback_integrity_restores_virtual_pages_and_filters_param_clear_preview() {
        // Param rollback payload excludes clearPreview keys from preview rewrites.
        let applied_res = json!({
            "rollback": {"a": 1.0, "b": 2.0},
            "clearPreview": ["a"],
        });
        let rb_preview = param_rollback_payload(&applied_res, true);
        assert_eq!(rb_preview, json!({"values": {"b": 2.0}, "preview": true, "clearPreview": ["a"]}));
        let rb_persist = param_rollback_payload(&applied_res, false);
        assert_eq!(
            rb_persist,
            json!({"values": {"a": 1.0, "b": 2.0}, "preview": false, "clearPreview": ["a"]})
        );

        // Multi-step rollback across virtual-texture MaterialSwap -> ProgramSwap -> UiSwap -> ParamSwap.
        let steps = vec![
            PlannedStep::MaterialSwap {
                changed: vec![json!({"slot": 3, "virtualTexture": true})],
            },
            PlannedStep::ProgramSwap {
                from_sha: "code-1".into(),
                to_sha: "code-2".into(),
            },
            PlannedStep::UiSwap {
                digest: "ui-2".into(),
                path: "interface.pui".into(),
            },
            PlannedStep::ParamSwap {
                values: json!({"speed": 5.0}).as_object().unwrap().clone(),
                preview: true,
                clear_preview: Vec::new(),
            },
        ];

        let vt_cache = std::cell::RefCell::new(vec!["b1:materials/3-v0-0-0.mat".to_string()]);
        let active_build = std::cell::RefCell::new("b1".to_string());
        let mut rolled_back = Vec::new();
        let err = execute_steps(
            &steps,
            |idx, step| match idx {
                0 => {
                    *active_build.borrow_mut() = "b2".into();
                    vt_cache.borrow_mut().clear();
                    vt_cache.borrow_mut().push("b2:materials/3-v0-0-0.mat".into());
                    Ok(json!({"swapped": step.kind()}))
                }
                1 | 2 => Ok(json!({"swapped": step.kind()})),
                _ => bail!("paramSwap rejected"),
            },
            |idx, step, _| {
                rolled_back.push((idx, step.kind()));
                if idx == 0 {
                    *active_build.borrow_mut() = "b1".into();
                    vt_cache.borrow_mut().clear();
                    vt_cache.borrow_mut().push("b1:materials/3-v0-0-0.mat".into());
                }
                Ok(json!({"restored": step.kind()}))
            },
        )
        .unwrap_err();
        assert!(err.recovered);
        assert_eq!(err.failed_index, 3);
        assert_eq!(
            rolled_back,
            vec![(2, "uiSwap"), (1, "programSwap"), (0, "materialSwap")]
        );
        assert_eq!(*active_build.borrow(), "b1");
        assert_eq!(*vt_cache.borrow(), vec!["b1:materials/3-v0-0-0.mat"]);

        // Partial rollback failure reports recovered = false while still attempting remaining steps.
        let mut attempted = Vec::new();
        let partial = execute_steps(
            &steps[..3],
            |idx, step| {
                if idx < 2 {
                    Ok(json!({"swapped": step.kind()}))
                } else {
                    bail!("uiSwap failed")
                }
            },
            |idx, step, _| {
                attempted.push((idx, step.kind()));
                if idx == 1 {
                    bail!("program rollback failed")
                }
                Ok(json!({"restored": step.kind()}))
            },
        )
        .unwrap_err();
        assert!(!partial.recovered);
        assert_eq!(attempted, vec![(1, "programSwap"), (0, "materialSwap")]);
        assert_eq!(partial.recovery.len(), 2);
        assert_eq!(partial.recovery[0]["rolledBack"], json!(false));
        assert_eq!(partial.recovery[1]["rolledBack"], json!(true));
    }

    #[test]
    fn materials_edit_plans_live_scene_swap_without_restart() {
        let p1 = project::template("blank").unwrap();
        let mut p2 = p1.clone();
        let brick = world::materials::presets::starter_materials()
            .remove("procedural_brick")
            .unwrap();
        p2.materials.insert("brick_wall".into(), brick);

        let s1 = snapshot_for(p1, "b1", "r1", "ui-1", "prog-1");
        let s2 = snapshot_for(p2, "b2", "r2", "ui-1", "prog-1");
        let plan = plan_between(
            std::path::Path::new("."),
            "b1",
            "b2",
            &s1,
            &s2,
            false,
            None,
            false,
        )
        .unwrap();
        assert!(plan.compatible, "issues: {:?}", plan.issues);
        assert!(!plan.restart_required);
        let kinds: Vec<_> = plan.steps.iter().map(PlannedStep::kind).collect();
        assert_eq!(kinds, vec!["sceneSwap"]);
    }
}
