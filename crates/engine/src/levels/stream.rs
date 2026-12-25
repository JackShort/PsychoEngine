//! Streamed worlds: inspection, the paged catalogue, paged manifests, and
//! per-cell packages/bundles.
//! The exporter cooks one shell foundation (shared roots, no ground). Each
//! catalogue page covers 16 x 16 cells with far terrain and stand-ins, paired
//! with a per-page manifest (`stream/manifests/{page}.json`) carrying SHA-256
//! digests and visual/model counts for every cell in the page. Worlds up to
//! `PAGED_MANIFEST_THRESHOLD` cells keep individual cell packages under
//! `stream/cells/`; larger worlds emit per-page cell bundles under
//! `stream/bundles/` so startup manifests stay small and bounded.
use super::*;
use std::collections::BTreeSet;
use std::sync::Arc;
use world::levels::cells::Cell;
use world::levels::stream::{self, Live, World, far};

/// Above this cell count, cell packages are bundled per catalogue page under
/// `stream/bundles/{page}.json` and indexed exclusively by per-page manifests
/// (`stream/manifests/{page}.json`) rather than listed inline in the startup manifest.
pub const PAGED_MANIFEST_THRESHOLD: u64 = 4096;

pub(super) fn open(p: &Project) -> Result<Arc<World>> {
    Ok(Arc::new(World::new(Arc::new(p.clone())).map_err(anyhow::Error::msg)?))
}
fn cell_key(c: Cell) -> String {
    format!("c{}_{}_{}", c[0], c[1], c[2])
}
fn file(c: Cell) -> String {
    format!("stream/cells/{}.json", cell_key(c))
}
fn page_file(p: [i32; 2], y: i32) -> String {
    format!("stream/pages/{}.json", far::page_name(p, y))
}
fn manifest_file(p: [i32; 2], y: i32) -> String {
    format!("stream/manifests/{}.json", far::page_name(p, y))
}
fn bundle_file(p: [i32; 2], y: i32) -> String {
    format!("stream/bundles/{}.json", far::page_name(p, y))
}
fn is_paged(w: &World, threshold: u64) -> bool {
    w.count() > threshold
}
fn pages(w: &World) -> Vec<([i32; 2], i32)> {
    let mut out = BTreeSet::new();
    if let Some(e) = &w.stream.extent {
        if e.min[0] <= e.max[0] && e.min[1] <= e.max[1] && e.min[2] <= e.max[2] {
            let px0 = e.min[0].div_euclid(far::PAGE);
            let px1 = e.max[0].div_euclid(far::PAGE);
            let pz0 = e.min[2].div_euclid(far::PAGE);
            let pz1 = e.max[2].div_euclid(far::PAGE);
            for px in px0..=px1 {
                for pz in pz0..=pz1 {
                    for y in e.min[1]..=e.max[1] {
                        out.insert(([px, pz], y));
                    }
                }
            }
        }
    }
    for &c in w.grid.origins.values() {
        out.insert((far::page_of(c).0, c[1]));
    }
    out.into_iter().collect()
}
fn page_cells(w: &World, page: [i32; 2], y: i32) -> Vec<Cell> {
    let mut out = Vec::new();
    for dz in 0..far::PAGE {
        for dx in 0..far::PAGE {
            let c = [page[0] * far::PAGE + dx, y, page[1] * far::PAGE + dz];
            if w.exists(c) {
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
pub(super) fn catalog(w: &World, c: &levels::Config) -> Value {
    catalog_with_threshold(w, c, PAGED_MANIFEST_THRESHOLD)
}
pub(super) fn catalog_with_threshold(w: &World, c: &levels::Config, threshold: u64) -> Value {
    let s = &w.stream;
    let size = w.size();
    let page_names = pages(w)
        .into_iter()
        .map(|(p, y)| far::page_name(p, y))
        .collect::<Vec<_>>();
    let mode = if is_paged(w, threshold) { "paged" } else { "inline" };
    json!({
        "version": 1,
        "initial": c.initial,
        "scenes": {c.initial.clone(): ""},
        "cancelInput": c.cancel_input,
        "stream": {
            "size": size,
            "segments": w.tiles.segments,
            "extent": s.extent,
            "initialCell": w.initial,
            "cells": w.count(),
            "named": w.grid.origins.len(),
            "page": far::PAGE,
            "farSamples": far::FAR_SAMPLES,
            "pages": page_names,
            "load": s.load(size),
            "release": s.release(size),
            "far": s.far,
            "folder": "stream/",
            "manifest": {
                "version": 1,
                "mode": mode,
                "threshold": threshold,
                "folder": "stream/manifests/",
                "bundleFolder": "stream/bundles/",
                "pages": page_names
            }
        }
    })
}

/// The one scene of a streamed world that carries models and texture slots:
/// the shared roots, then one entity for each look its cells place.
pub(super) fn shell(p: &Project, c: &levels::Config) -> Result<Project> {
    Ok(dressed(&open(p)?, c)?.0)
}
fn dressed(w: &Arc<World>, c: &levels::Config) -> Result<(Project, stream::Looks)> {
    let mut shell = stream::region::shell(w, &c.initial).map_err(anyhow::Error::msg)?;
    let looks = stream::Looks::new(w);
    shell.scene.entities.extend(looks.visuals.iter().enumerate().map(|(i, v)| world::Entity {
        // An authored ID never holds a tilde.
        id: format!("cell~look~{i}"),
        name: String::new(),
        parent: None,
        tags: vec![],
        components: world::Components { visual: Some(v.clone()), ..Default::default() },
    }));
    Ok((shell, looks))
}

/// Cook the shell, every catalogue page, per-page manifests, and either inline
/// cell packages or per-page cell bundles (for worlds above `PAGED_MANIFEST_THRESHOLD`).
pub(super) fn cook(p: &Project, c: &levels::Config, root: &Path, dir: &Path, kept: Option<&dyn project::Keep>) -> Result<()> {
    cook_with_threshold(p, c, root, dir, PAGED_MANIFEST_THRESHOLD, kept)
}
pub(super) fn cook_with_threshold(
    p: &Project,
    c: &levels::Config,
    root: &Path,
    dir: &Path,
    threshold: u64,
    kept: Option<&dyn project::Keep>,
) -> Result<()> {
    let w = open(p)?;
    let paged = is_paged(&w, threshold);
    let (shell, looks) = dressed(&w, c)?;
    if let Some(e) = shell.scene.entities.iter().find(|e| e.components.prop.is_some()) {
        bail!("{}: every cell shares this Prop, but a Prop is part of the level's fixed mesh and would jump when the frame origin moves. Give the entity a Visual instead", e.id)
    }
    project::cook_scope_with(&shell, None, Some(&looks), root, dir, kept).context("cook streamed shell")?;
    fs::create_dir_all(dir.join("stream/pages"))?;
    fs::create_dir_all(dir.join("stream/manifests"))?;
    if paged {
        fs::create_dir_all(dir.join("stream/bundles"))?;
    } else {
        fs::create_dir_all(dir.join("stream/cells"))?;
    }

    for (page, y) in pages(&w) {
        let pname = far::page_name(page, y);
        let pfile = page_file(page, y);
        // Threads share the cells of a page. The world keeps what each derived
        // for its neighbours, and the results come back in catalogue order.
        let cells = page_cells(&w, page, y);
        crate::pack::each(&cells, |&cell| w.content(cell).map(drop).map_err(anyhow::Error::msg))?;
        let page_data = far::page(&w, page, y).map_err(anyhow::Error::msg)?;
        let page_bytes = serde_json::to_vec(&page_data)?;
        let page_sha = crate::pack::sha(&page_bytes);
        project::atomic(dir.join(&pfile), page_bytes.clone())?;

        let mut manifest_cells = serde_json::Map::new();
        let mut bundle_cells = serde_json::Map::new();
        let made = crate::pack::each(&cells, |&cell| {
            let key = cell_key(cell);
            let data = far::package(&w, cell).map_err(anyhow::Error::msg)?;
            let bytes = serde_json::to_vec(&data)?;
            let sha = crate::pack::sha(&bytes);
            let entities = data["entities"].as_u64().unwrap_or(0);
            let models = data["hlod"]["modelVisuals"].as_u64().unwrap_or(0);
            let assets = data["assets"]
                .as_object()
                .map(|m| m.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            let mut meta = json!({
                "cell": cell,
                "name": data["name"],
                "bytes": bytes.len(),
                "sha256": sha,
                "entities": entities,
                "models": models,
                "assets": assets
            });
            if !paged {
                let cpath = file(cell);
                meta["path"] = json!(cpath);
                project::atomic(dir.join(cpath), bytes)?;
            }
            Ok((key, meta, paged.then_some(data)))
        })?;
        for (key, meta, data) in made {
            if let Some(data) = data {
                bundle_cells.insert(key.clone(), data);
            }
            manifest_cells.insert(key, meta);
        }
        // The next page is often beside this one, and shares its border.
        let middle = [page[0] * far::PAGE + far::PAGE / 2, y, page[1] * far::PAGE + far::PAGE / 2];
        w.trim(middle, far::PAGE as u32 / 2 + 2);

        let mut page_manifest = json!({
            "version": 1,
            "mode": if paged { "paged" } else { "inline" },
            "page": page,
            "y": y,
            "name": pname,
            "pageFile": {
                "path": pfile,
                "bytes": page_bytes.len(),
                "sha256": page_sha
            },
            "cellCount": manifest_cells.len(),
            "cells": manifest_cells
        });
        if paged {
            let bfile = bundle_file(page, y);
            let bundle = json!({
                "version": 1,
                "page": page,
                "y": y,
                "name": pname,
                "cells": bundle_cells
            });
            let bundle_bytes = serde_json::to_vec(&bundle)?;
            let bundle_sha = crate::pack::sha(&bundle_bytes);
            page_manifest["bundle"] = json!({
                "path": bfile,
                "bytes": bundle_bytes.len(),
                "sha256": bundle_sha
            });
            project::atomic(dir.join(&bfile), bundle_bytes)?;
        }
        project::atomic(
            dir.join(manifest_file(page, y)),
            serde_json::to_vec(&page_manifest)?,
        )?;
    }

    project::atomic(
        dir.join("levels.json"),
        serde_json::to_vec(&catalog_with_threshold(&w, c, threshold))?,
    )
}

/// Every streamed resource beside the shell, in catalogue order.
/// In paged mode (`w.count() > PAGED_MANIFEST_THRESHOLD`), startup manifests
/// carry only pages, per-page manifests, and per-page bundles—never thousands
/// of individual `stream/cells/*` entries.
pub(super) fn files(p: &Project) -> Result<Vec<String>> {
    files_with_threshold(p, PAGED_MANIFEST_THRESHOLD)
}
pub(super) fn files_with_threshold(p: &Project, threshold: u64) -> Result<Vec<String>> {
    let w = open(p)?;
    let paged = is_paged(&w, threshold);
    let page_list = pages(&w);
    let mut out = Vec::new();
    for &(page, y) in &page_list {
        out.push(page_file(page, y));
    }
    for &(page, y) in &page_list {
        out.push(manifest_file(page, y));
    }
    if paged {
        for &(page, y) in &page_list {
            out.push(bundle_file(page, y));
        }
    } else {
        out.extend((0..w.count()).map(|i| file(w.nth(i).unwrap())));
    }
    Ok(out)
}

pub(super) fn verify(
    root: &Path,
    entries: &serde_json::Map<String, Value>,
    p: &Project,
    c: &levels::Config,
) -> Result<()> {
    verify_with_threshold(root, entries, p, c, PAGED_MANIFEST_THRESHOLD)
}
pub(super) fn verify_with_threshold(
    root: &Path,
    entries: &serde_json::Map<String, Value>,
    p: &Project,
    c: &levels::Config,
    threshold: u64,
) -> Result<()> {
    let w = open(p)?;
    let paged = is_paged(&w, threshold);
    let expected_mode = if paged { "paged" } else { "inline" };
    let actual: Value = serde_json::from_slice(&crate::pack::read_logical(
        root,
        "levels.json",
        entries.get("levels.json"),
    )?)?;
    ensure!(
        actual == catalog_with_threshold(&w, c, threshold),
        "streamed level index does not match world catalog"
    );
    for key in files_with_threshold(p, threshold)? {
        let item = entries
            .get(&key)
            .with_context(|| format!("streamed world is missing {key}"))?;
        ensure!(
            item["startup"] == false,
            "streamed resource {key} in startup budget"
        );
    }
    if paged {
        ensure!(
            !entries.keys().any(|k| k.starts_with("stream/cells/")),
            "paged streamed world must not inline individual stream/cells/* packages in startup manifest"
        );
    }
    for key in ["scenery.json", "scenery/foundation.mesh"] {
        ensure!(entries.contains_key(key), "streamed shell is missing {key}");
    }

    // Each page's cells are files of their own, so threads share the pages.
    crate::pack::each(&pages(&w), |&(page, y)| {
        let pname = far::page_name(page, y);
        let mfile = manifest_file(page, y);
        let pfile = page_file(page, y);
        let manifest: Value = serde_json::from_slice(&crate::pack::read_logical(
            root,
            &mfile,
            entries.get(&mfile),
        )?)?;
        ensure!(
            manifest["version"] == 1
                && manifest["mode"] == expected_mode
                && manifest["name"] == pname
                && manifest["page"] == json!(page)
                && manifest["y"] == json!(y),
            "invalid page manifest header in {mfile}"
        );
        let page_bytes = crate::pack::read_logical(root, &pfile, entries.get(&pfile))?;
        ensure!(
            manifest["pageFile"]["path"] == pfile
                && manifest["pageFile"]["bytes"].as_u64() == Some(page_bytes.len() as u64)
                && manifest["pageFile"]["sha256"].as_str() == Some(crate::pack::sha(&page_bytes).as_str()),
            "page manifest {mfile} does not match {pfile}"
        );
        let expected_cells = page_cells(&w, page, y);
        let cells_map = manifest["cells"]
            .as_object()
            .with_context(|| format!("missing cells table in {mfile}"))?;
        ensure!(
            manifest["cellCount"].as_u64() == Some(expected_cells.len() as u64)
                && cells_map.len() == expected_cells.len(),
            "page manifest {mfile} cell count mismatch"
        );

        if paged {
            let bfile = bundle_file(page, y);
            let bundle_bytes = crate::pack::read_logical(root, &bfile, entries.get(&bfile))?;
            ensure!(
                manifest["bundle"]["path"] == bfile
                    && manifest["bundle"]["bytes"].as_u64() == Some(bundle_bytes.len() as u64)
                    && manifest["bundle"]["sha256"].as_str() == Some(crate::pack::sha(&bundle_bytes).as_str()),
                "page manifest {mfile} bundle digest does not match {bfile}"
            );
            let bundle: Value = serde_json::from_slice(&bundle_bytes)?;
            let bundle_cells = bundle["cells"]
                .as_object()
                .with_context(|| format!("missing cells map in {bfile}"))?;
            ensure!(
                bundle["version"] == 1
                    && bundle["name"] == pname
                    && bundle_cells.len() == expected_cells.len(),
                "bundle {bfile} cell table mismatch"
            );
            for cell in expected_cells {
                let key = cell_key(cell);
                let meta = cells_map
                    .get(&key)
                    .with_context(|| format!("page manifest {mfile} missing cell {key}"))?;
                let payload = bundle_cells
                    .get(&key)
                    .with_context(|| format!("bundle {bfile} missing cell {key}"))?;
                let raw = serde_json::to_vec(payload)?;
                ensure!(
                    meta["bytes"].as_u64() == Some(raw.len() as u64)
                        && meta["sha256"].as_str() == Some(crate::pack::sha(&raw).as_str()),
                    "bundled cell {key} in {bfile} failed digest verification against {mfile}"
                );
            }
        } else {
            for cell in expected_cells {
                let key = cell_key(cell);
                let cfile = file(cell);
                let meta = cells_map
                    .get(&key)
                    .with_context(|| format!("page manifest {mfile} missing cell {key}"))?;
                ensure!(
                    meta["path"] == cfile,
                    "page manifest {mfile} cell {key} path mismatch"
                );
                let raw = crate::pack::read_logical(root, &cfile, entries.get(&cfile))?;
                ensure!(
                    meta["bytes"].as_u64() == Some(raw.len() as u64)
                        && meta["sha256"].as_str() == Some(crate::pack::sha(&raw).as_str()),
                    "inline cell {cfile} failed digest verification against {mfile}"
                );
            }
        }
        Ok(())
    })?;
    Ok(())
}

/// level.inspect and level.members for a streamed world.
pub(super) fn inspect(p: &Project, c: &levels::Config, rev: &str, op: &str, a: &Value) -> Result<Value> {
    let w = open(p)?;
    let size = w.size();
    let s = &w.stream;
    let paged = is_paged(&w, PAGED_MANIFEST_THRESHOLD);
    if let Some(name) = a.opt("id") {
        let cell = w.cell(name).with_context(|| format!("unknown cell {name}"))?;
        let content = w.content(cell).map_err(anyhow::Error::msg)?;
        if op == "level.members" {
            let rows = content
                .entities
                .iter()
                .map(|e| {
                    let k = &e.components;
                    json!({
                        "id": e.id,
                        "parent": e.parent,
                        "tags": e.tags,
                        "owner": name,
                        "stamped": stream::stamped_home(&e.id).is_some(),
                        "actor": k.driver.is_some() || k.body.is_some(),
                        "body": k.body.as_ref().map(|b| b.kind),
                        "visual": k.visual.is_some()
                    })
                })
                .collect();
            let mut out = page(rows, &format!("{rev}:level:{name}"), a)?;
            out["revision"] = json!(rev);
            out["id"] = json!(name);
            out["cell"] = json!(cell);
            return Ok(out);
        }
        let (proxies, _) = far::proxies(&content);
        let (_, assets, hlod) = far::visuals(&w, &content);
        let (pcoord, _) = far::page_of(cell);
        let mut row = json!({
            "revision": rev,
            "enabled": true,
            "stream": true,
            "id": name,
            "cell": cell,
            "named": w.grid.origins.contains_key(name),
            "entities": content.entities.len(),
            "roots": content.trees.len(),
            "actors": content.actors,
            "visuals": proxies.len() / far::STRIDE,
            "models": hlod.model_visuals,
            "assets": assets.keys().collect::<Vec<_>>(),
            "package": if paged { bundle_file(pcoord, cell[1]) } else { file(cell) },
            "manifest": manifest_file(pcoord, cell[1]),
            "page": far::page_name(pcoord, cell[1])
        });
        if let Some(at) = a.get("at") {
            let at: [f32; 3] =
                serde_json::from_value(at.clone()).context("expected at:[x,y,z] in this cell's frame")?;
            row["live"] = opening(&w, cell, at)?;
        }
        return Ok(row);
    }
    ensure!(op == "level.inspect", "choose a cell id");
    let start = match a.opt("cursor") {
        Some(t) => t
            .rsplit_once(':')
            .filter(|v| v.0 == rev)
            .context("cursor_expired")?
            .1
            .parse::<u64>()?,
        None => 0,
    };
    let limit = a.int("limit", 25)?.clamp(1, 250) as u64;
    let total = w.count();
    let rows = (start..total.min(start + limit))
        .map(|i| {
            let cell = w.nth(i).unwrap();
            let content = w.content(cell).map_err(anyhow::Error::msg)?;
            Ok(json!({
                "name": content.name,
                "cell": cell,
                "entities": content.entities.len(),
                "actors": content.actors.len()
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    let end = start + rows.len() as u64;
    let initial = w.initial;
    let focus = match &w.grid.focus {
        Some(id) => p
            .by_id(id)
            .map(|e| e.components.transform.translation)
            .unwrap_or_default(),
        None => [0.; 3],
    };
    Ok(json!({
        "revision": rev,
        "enabled": true,
        "stream": true,
        "initial": c.initial,
        "version": c.version,
        "size": size,
        "extent": s.extent,
        "cells": total,
        "named": w.grid.origins.len(),
        "shared": c.shared,
        "references": c.references,
        "manifestMode": if paged { "paged" } else { "inline" },
        "stamps": s.stamps.iter().map(|v| json!({"id": v.id, "prefab": v.prefab, "count": v.count, "chance": v.chance})).collect::<Vec<_>>(),
        "load": s.load(size),
        "release": s.release(size),
        "recenter": s.recenter(),
        "budget": s.budget,
        "far": s.far,
        "opening": opening(&w, initial, focus)?,
        "catalog": {
            "rows": rows,
            "total": total,
            "truncated": end < total,
            "cursor": (end < total).then(|| format!("{rev}:{end}"))
        }
    }))
}

/// The live set a focus at `at` (metres in `cell`'s frame) opens with.
fn opening(w: &World, cell: Cell, at: [f32; 3]) -> Result<Value> {
    let focus = world::levels::cells::Address::new(cell, at, w.size()).map_err(anyhow::Error::msg)?;
    let live = Live::open(w, cell, &[focus]);
    Ok(live.view(w, &[focus]))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "pe-stream-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample_stream_project(width: i32) -> Project {
        let half = width / 2;
        let min = [-half, 0, -half];
        let max = [min[0] + width - 1, 0, min[2] + width - 1];
        serde_json::from_value(json!({
            "game": {
                "schema": 1, "id": "atlas_export", "name": "AtlasExport", "scene": "atlas_export",
                "seed": 1, "tickLimit": 2000, "rules": "main",
                "terrain": {"form": "flat", "water": "dry"}, "environment": {},
                "play": {
                    "state": {},
                    "physics": {"gravity": [0, 0, 0]},
                    "levels": {
                        "version": 1, "initial": "start", "shared": ["camera", "hero"],
                        "references": ["hero"],
                        "scenes": {"start": {}},
                        "cells": {
                            "size": 32, "origins": {"start": [0, 0, 0]}, "focus": "hero",
                            "terrain": {"segments": 8, "seed": 9, "relief": 0.4, "ridges": 3},
                            "stream": {
                                "extent": {"min": min, "max": max},
                                "assign": true,
                                "stamps": [
                                    {"id": "crate", "prefab": "crate", "count": 1, "seed": 4, "margin": 2, "skipInitial": false}
                                ],
                                "budget": {"maxLive": 25, "loadsPerTick": 4, "maxEntities": 4096, "maxParked": 16}
                            }
                        }
                    }
                }
            },
            "scene": {
                "schema": 1, "scene": "atlas_export",
                "prefabs": {
                    "crate": {
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}},
                        "Visual": {"kind": "box", "size": [1, 1, 1], "color": "#A07040"},
                        "Transform": {"translation": [0, 0.5, 0]}
                    }
                },
                "entities": [
                    {"id": "camera", "name": "Eye", "components": {"Transform": {"translation": [0, 6, 9]}, "Camera": {"target": [0, 0, 0], "fov": 55}}},
                    {"id": "hero", "name": "Hero", "components": {"Transform": {"translation": [0, 1, 0]}, "Driver": {}}}
                ]
            },
            "scripts": {"main": "return {step(f){return {}}}"}
        }))
        .unwrap()
    }

    fn build_entries(dir: &Path, streamed_files: &[String]) -> serde_json::Map<String, Value> {
        let mut entries = serde_json::Map::new();
        for key in ["levels.json", "scenery.json", "scenery/foundation.mesh"] {
            let bytes = fs::read(dir.join(key)).unwrap();
            entries.insert(
                key.into(),
                json!({"startup": true, "bytes": bytes.len(), "sha256": crate::pack::sha(&bytes)}),
            );
        }
        for key in streamed_files {
            let bytes = fs::read(dir.join(key)).unwrap();
            entries.insert(
                key.clone(),
                json!({"startup": false, "bytes": bytes.len(), "sha256": crate::pack::sha(&bytes)}),
            );
        }
        entries
    }

    #[test]
    fn inline_stream_export_writes_page_manifests_and_verifies_digests() {
        let p = sample_stream_project(4);
        let c = levels::config(&p).unwrap();
        let tmp = TempDir::new("inline");
        let root = tmp.path().join("proj");
        let out = tmp.path().join("dist");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&out).unwrap();

        cook(&p, c, &root, &out, None).unwrap();
        let listed = files(&p).unwrap();
        assert!(listed.iter().any(|k| k.starts_with("stream/pages/")));
        assert!(listed.iter().any(|k| k.starts_with("stream/manifests/")));
        assert_eq!(listed.iter().filter(|k| k.starts_with("stream/cells/")).count(), 16);

        let entries = build_entries(&out, &listed);
        verify(&out, &entries, &p, c).unwrap();

        let index: Value = serde_json::from_slice(&fs::read(out.join("levels.json")).unwrap()).unwrap();
        assert_eq!(index["stream"]["manifest"]["mode"], "inline");
        assert_eq!(index["stream"]["cells"], 16);

        // The scene holds the crate's model once, with room for the live set.
        // No label, slot or traced model belongs to a cell.
        let scenery: Value = serde_json::from_slice(&fs::read(out.join("scenery.json")).unwrap()).unwrap();
        let crates = &scenery["visuals"]["cells"]["box"];
        assert!(crates["places"].as_u64().unwrap() >= 9, "{}", scenery["visuals"]);
        assert_eq!(scenery["visuals"]["models"].as_array().unwrap().len(), 1);
        assert_eq!(scenery["visuals"]["slots"], json!([]));
        assert!(!scenery["labels"].to_string().contains("~look~"), "{}", scenery["labels"]);

        // A preview cooks again when a mesh changes that only a stamp places.
        let mut stamped = p.clone();
        let visual = stamped.scene.prefabs.get_mut("crate").unwrap().visual.as_mut().unwrap();
        (visual.kind, visual.asset) = ("model".into(), Some("chest".into()));
        let mut key = |digest: &str| {
            let asset = json!({"digest": digest, "format": "glb", "source": "", "license": ""});
            stamped.assets.insert("chest".into(), serde_json::from_value(asset).unwrap());
            crate::preview::cook_key(&stamped).unwrap()
        };
        assert_ne!(key("a"), key("b"));

        // Tampering with an inline cell package fails digest verification against the page manifest.
        let cell_path = out.join("stream/cells/c0_0_0.json");
        let mut raw = fs::read(&cell_path).unwrap();
        raw.push(b' ');
        fs::write(&cell_path, raw).unwrap();
        let err = verify(&out, &entries, &p, c).unwrap_err().to_string();
        assert!(err.contains("failed digest verification"), "{err}");
    }

    #[test]
    fn paged_stream_export_bundles_cells_and_keeps_startup_manifest_bounded() {
        // 1) Cook and verify a 20x20 (400-cell, 4-page) world in paged mode using threshold = 64.
        let p = sample_stream_project(20);
        let c = levels::config(&p).unwrap();
        let tmp = TempDir::new("paged");
        let root = tmp.path().join("proj");
        let out = tmp.path().join("dist");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&out).unwrap();

        let threshold = 64;
        cook_with_threshold(&p, c, &root, &out, threshold, None).unwrap();
        let listed = files_with_threshold(&p, threshold).unwrap();
        assert!(
            !listed.iter().any(|k| k.starts_with("stream/cells/")),
            "paged mode must not list individual stream/cells/* in startup manifest"
        );
        // 4 pages -> 4 page files + 4 page manifests + 4 bundles = 12 entries instead of 400+!
        assert_eq!(listed.len(), 12, "{listed:?}");

        let entries = build_entries(&out, &listed);
        verify_with_threshold(&out, &entries, &p, c, threshold).unwrap();

        let index: Value = serde_json::from_slice(&fs::read(out.join("levels.json")).unwrap()).unwrap();
        assert_eq!(index["stream"]["manifest"]["mode"], "paged");
        assert_eq!(index["stream"]["manifest"]["pages"].as_array().unwrap().len(), 4);

        // Injecting an inline stream/cells/* entry into a paged manifest is rejected.
        let mut with_inline = entries.clone();
        with_inline.insert("stream/cells/c0_0_0.json".into(), json!({"startup": false}));
        let err = verify_with_threshold(&out, &with_inline, &p, c, threshold)
            .unwrap_err()
            .to_string();
        assert!(err.contains("must not inline"), "{err}");

        // A shared Prop could not follow the frame origin.
        let mut fixed = p.clone();
        fixed.scene.entities.iter_mut().find(|e| e.id == "hero").unwrap().components.prop = Some(world::Prop::default());
        let err = cook_with_threshold(&fixed, levels::config(&fixed).unwrap(), &root, &out, threshold, None).unwrap_err().to_string();
        assert!(err.contains("hero: every cell shares this Prop"), "{err}");

        // Tampering with a bundled cell fails bundle & cell verification.
        let bpath = out.join("stream/bundles/p0_0_0.json");
        let mut bundle: Value = serde_json::from_slice(&fs::read(&bpath).unwrap()).unwrap();
        bundle["cells"]["c0_0_0"]["entities"] = json!(999);
        fs::write(&bpath, serde_json::to_vec(&bundle).unwrap()).unwrap();
        let err = verify_with_threshold(&out, &entries, &p, c, threshold)
            .unwrap_err()
            .to_string();
        assert!(err.contains("bundle digest"), "{err}");

        // 2) Verify default threshold (4,096) automatically switches a 128x128 (16,384-cell)
        //    world to paged mode with 85x fewer startup manifest entries.
        let big = sample_stream_project(128);
        let big_c = levels::config(&big).unwrap();
        let big_w = open(&big).unwrap();
        let cat = catalog(&big_w, big_c);
        assert_eq!(cat["stream"]["cells"], 16_384);
        assert_eq!(cat["stream"]["manifest"]["mode"], "paged");
        assert_eq!(cat["stream"]["pages"].as_array().unwrap().len(), 64);
        let big_files = files(&big).unwrap();
        assert_eq!(big_files.len(), 64 * 3);
        assert!(!big_files.iter().any(|k| k.starts_with("stream/cells/")));
    }
}
