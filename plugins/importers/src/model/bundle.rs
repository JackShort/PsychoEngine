//! An immutable intermediate contains only validated local geometry, curves,
//! compressed texture levels and rig metadata. There is no live scene import.
use super::*;
use engine::{assets, error::id};
use art::material;
use std::path::Path;
use world::Project;

const MAGIC: &[u8] = b"VMD1";
impl Package {
    /// Inspection, derivatives and final baking must share identical streams.
    pub(super) fn for_asset(asset: &world::Asset, bytes: &[u8]) -> Result<Self> {
        let mut package = if asset.format == "model" {
            Self::read(bytes)?
        } else {
            convert(&asset.source, bytes, &asset.settings)?
        };
        if let Some(report) = asset.settings.get("report") {
            package.report = report.clone();
        }
        if asset.format == "model" {
            vertex_colors::compatibility(&mut package.imported, &mut package.report);
        }
        Ok(package)
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        let mut out = MAGIC.to_vec();
        let metadata = serde_json::to_vec(&self.imported.model)?;
        let base = &self.imported.stream;
        let detail = &self.imported.detail;
        for n in [
            metadata.len(),
            base.byte_len(),
            detail.byte_len(),
            self.maps.len(),
        ] {
            out.extend_from_slice(&u32::try_from(n)?.to_le_bytes());
        }
        out.extend(metadata);
        base.write(&mut out);
        detail.write(&mut out);
        for data in &self.maps {
            out.extend_from_slice(&u32::try_from(data.len())?.to_le_bytes());
            out.extend_from_slice(data)
        }
        Ok(out)
    }
    pub(super) fn read(mut data: &[u8]) -> Result<Self> {
        fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
            let (a, b) = bytes.split_at_checked(n).context("truncated model")?;
            *bytes = b;
            Ok(a)
        }
        fn size(bytes: &mut &[u8]) -> Result<usize> {
            Ok(u32::from_le_bytes(take(bytes, 4)?.try_into()?) as usize)
        }
        ensure!(take(&mut data, 4)? == MAGIC, "unsupported model version");
        let metadata = size(&mut data)?;
        let coarse = size(&mut data)?;
        let high = size(&mut data)?;
        let layers = size(&mut data)?;
        ensure!(layers <= MAX_TEXTURES, "model texture capacity");
        let mut model: Model = serde_json::from_slice(take(&mut data, metadata)?)?;
        let stream = Stream::read_for(take(&mut data, coarse)?, true).map_err(anyhow::Error::msg)?;
        let detail = Stream::read_for(take(&mut data, high)?, true).map_err(anyhow::Error::msg)?;
        model.validate_for(&stream, true).map_err(anyhow::Error::msg)?;
        model.validate_detail_for(&detail, true).map_err(anyhow::Error::msg)?;
        let mut maps = vec![];
        for _ in 0..layers {
            let n = size(&mut data)?;
            maps.push(take(&mut data, n)?.to_vec())
        }
        ensure!(data.is_empty(), "trailing model data");
        let mut averages = BTreeMap::new();
        for part in &mut model.pieces {
            let m = &mut part.material;
            if let Some(index) = m.emissive_map.filter(|_| m.emissive_average.is_none()) {
                let mean = match averages.get(&index) {
                    Some(&mean) => mean,
                    None => {
                        let raw = maps.get(index as usize).context("missing emissive map")?;
                        let tiles = material::parse(raw).map_err(anyhow::Error::msg)?;
                        let tile = tiles
                            .first()
                            .context("empty emissive map")?
                            .decode()
                            .map_err(anyhow::Error::msg)?;
                        let mean = maps::average(&tile.color, false);
                        averages.insert(index, mean);
                        mean
                    }
                };
                m.emissive_average = Some(mean);
            }
        }
        Ok(Self {
            imported: Imported {
                model,
                stream,
                detail,
            },
            maps,
            report: Value::Null,
        })
    }
}
/// Give a model other geometry and keep its images.
pub fn derive(
    asset: &world::Asset,
    bytes: &[u8],
    change: &mut dyn FnMut(Imported) -> Result<Imported>,
) -> Result<Vec<u8>> {
    let mut package = Package::for_asset(asset, bytes)?;
    package.imported = change(package.imported)?;
    let used = package.imported.model.pieces.iter().filter_map(|p| p.material.texture);
    ensure!(
        used.max().is_none_or(|t| (t as usize) < package.maps.len()),
        "a derived model names an image that its source does not have"
    );
    package.encode()
}
/// Hold the blend shapes and animation of a scene to what the project's target
/// can carry.
pub(super) fn check_records(name: &str, deltas: usize, keys: usize, native: bool) -> Result<()> {
    let cap = art::visual::max_morph_deltas(native);
    let key_cap = max_keys(native);
    let hint = if native {
        ""
    } else {
        ", or set game.budgets.target to \"native\" for a desktop game"
    };
    ensure!(
        deltas <= cap,
        "blend shape geometry exceeds scene capacity at {name:?}: {deltas} stored records (deltas and indices) > {cap}. Reduce triangles or blend shapes{hint}"
    );
    ensure!(
        keys <= key_cap,
        "animation exceeds scene capacity at {name:?}: {keys} keys > {key_cap}. Use fewer clips or a lower sampling rate{hint}"
    );
    Ok(())
}
pub fn describe(file: &str, data: &[u8], settings: &Value) -> Result<Value> {
    Ok(convert(file, data, settings)?.report)
}
pub fn import_local(file: &str, bytes: &[u8], settings: &Value) -> Result<(Vec<u8>, Value)> {
    import_local_with_limit(file, bytes, settings, world::budgets::UNLIMITED_BYTES)
}
pub fn import_local_with_limit(
    file: &str,
    bytes: &[u8],
    settings: &Value,
    max_file_bytes: u64,
) -> Result<(Vec<u8>, Value)> {
    let package = convert_with_limit(file, bytes, settings, max_file_bytes)?;
    Ok((package.encode()?, package.report))
}
pub fn from_fab(root: &Path, p: &mut Project, a: &Value) -> Result<Value> {
    let key = id(a.text("id")?)?;
    let (meta, raw) = surfaces::local_source(root, a.text("digest")?)?;
    let mut settings = a.get("settings").cloned().unwrap_or_else(|| json!({}));
    ensure!(settings.is_object(), "model settings must be an object");
    let (content, mut report) = import_local_with_limit(
        meta.text("file")?,
        &raw,
        &settings,
        p.budgets().assets.max_file_bytes,
    )?;
    separate_motion(&mut settings, &mut report);
    settings["report"] = report.clone();
    settings["importer"] = json!(2);
    let mut result = surfaces::stage(
        root,
        p,
        key,
        &meta,
        "model",
        &content,
        &settings,
        a,
    )?;
    result["report"] = report;
    result["modifications"] = json!(
        "Triangulation, PBR texture conversion, animation tracks and two levels of detail for real-time rendering."
    );
    Ok(result)
}
pub use engine::importers::CookedModels as ProjectModels;
#[derive(Clone)]
struct AssetContribution {
    name: String,
    stream_vertices: usize,
    detail_vertices: usize,
    stream_indices: usize,
    detail_indices: usize,
}
impl AssetContribution {
    fn vertices(&self) -> usize {
        self.stream_vertices + self.detail_vertices
    }
    fn indices(&self) -> usize {
        self.stream_indices + self.detail_indices
    }
}
fn geometry_report(
    geom: world::ResolvedGeometryBudgets,
    contributors: &[AssetContribution],
) -> Value {
    let stream_v: usize = contributors.iter().map(|c| c.stream_vertices).sum();
    let detail_v: usize = contributors.iter().map(|c| c.detail_vertices).sum();
    let stream_i: usize = contributors.iter().map(|c| c.stream_indices).sum();
    let detail_i: usize = contributors.iter().map(|c| c.detail_indices).sum();
    let total_v = stream_v + detail_v;
    let total_i = stream_i + detail_i;
    let mut top = contributors.to_vec();
    top.sort_by(|a, b| {
        b.vertices()
            .max(b.indices() / 3)
            .cmp(&a.vertices().max(a.indices() / 3))
            .then_with(|| a.name.cmp(&b.name))
    });
    top.truncate(8);
    let mut warnings = Vec::new();
    let v_ratio = if geom.vertices > 0 {
        total_v as f64 / geom.vertices as f64
    } else {
        0.
    };
    let i_ratio = if geom.indices > 0 {
        total_i as f64 / geom.indices as f64
    } else {
        0.
    };
    if v_ratio >= world::budgets::WARN_RATIO {
        warnings.push(format!(
            "geometry.vertices at {total_v}/{} ({:.0}%; stream {stream_v} + detail {detail_v})",
            geom.vertices,
            v_ratio * 100.
        ));
    }
    if i_ratio >= world::budgets::WARN_RATIO {
        warnings.push(format!(
            "geometry.indices at {total_i}/{} ({:.0}%; stream {stream_i} + detail {detail_i})",
            geom.indices,
            i_ratio * 100.
        ));
    }
    json!({
        "stream": { "vertices": stream_v, "indices": stream_i },
        "detail": { "vertices": detail_v, "indices": detail_i },
        "total": { "vertices": total_v, "indices": total_i },
        "limits": { "vertices": geom.vertices, "indices": geom.indices },
        "warnings": warnings,
        "topContributors": top.into_iter().map(|c| json!({
            "asset": c.name,
            "vertices": c.vertices(),
            "indices": c.indices(),
            "streamVertices": c.stream_vertices,
            "detailVertices": c.detail_vertices,
            "streamIndices": c.stream_indices,
            "detailIndices": c.detail_indices,
        })).collect::<Vec<_>>(),
    })
}
/// The model assets an export includes: those a `Visual` in the scene or in
/// a stamped prefab uses.
pub(super) fn exported(p: &Project) -> impl Iterator<Item = (&String, &world::Asset)> {
    let stamped = world::levels::stream::stamped_visuals(p);
    p.assets.iter().filter(move |(name, a)| {
        matches!(a.format.as_str(), "glb" | "gltf" | "model")
            && (stamped.iter().any(|(_, v)| v.uses(name))
                || p.scene
                .entities
                .iter()
                .any(|e| e.components.visual.as_ref().is_some_and(|v| v.uses(name))))
    })
}
/// Inspect combined `stream` and `detail` geometry usage for a project before export.
pub fn geometry_usage(root: &Path, p: &Project) -> Result<Value> {
    let geom = p.budgets().geometry;
    let mut contributors = Vec::new();
    for (name, a) in exported(p) {
        let bytes = assets::bytes(root, a)?;
        let data = Package::for_asset(a, &bytes)
            .map_err(|e| anyhow::anyhow!("Visual asset {name:?} could not be prepared. {e:#}"))?;
        contributors.push(AssetContribution {
            name: name.clone(),
            stream_vertices: data.imported.stream.vertices.len(),
            detail_vertices: data.imported.detail.vertices.len(),
            stream_indices: data.imported.stream.indices.len(),
            detail_indices: data.imported.detail.indices.len(),
        });
    }
    Ok(geometry_report(geom, &contributors))
}
/// User-authored slots are fixed. Assign only free slots to automatic maps,
/// deduplicating multiple models which share a texture set in deterministic order.
pub fn for_project(root: &Path, p: &Project) -> Result<ProjectModels> {
    let geom = p.budgets().geometry;
    let mut pool = layers::Pool::new(p)?;
    let mut materials = vec![];
    let mut models = BTreeMap::new();
    let mut contributors = Vec::new();
    let mut deltas = 0usize;
    let mut keys = 0;
    let exported = exported(p).collect::<Vec<_>>();
    let open = |&(name, a): &(&String, &world::Asset)| {
        let bytes = assets::bytes(root, a)?;
        Package::for_asset(a, &bytes).map_err(|e| anyhow::anyhow!("Visual asset {name:?} could not be prepared. {e:#}"))
    };
    // Every package brings its own copies of the maps it shares, so only a
    // few are open at once.
    let opened = exported.chunks(32).flat_map(|some| art::work::spread(some, |(_, a)| a.bytes as usize, open));
    for (&(name, _), data) in exported.iter().zip(opened) {
        let data = data?;
        let mut remap = Vec::new();
        for (layer, raw) in data.maps.into_iter().enumerate() {
            let key = world::digest(&raw);
            let placed = pool.place(&key);
            let Some(slot) = placed.slot else {
                bail!("{}", layers::overflow(root, p)?)
            };
            remap.push(slot);
            if !placed.first {
                continue;
            }
            let tiles = material::parse(&raw).map_err(anyhow::Error::msg)?;
            let detail_edge = material::detail::stack(&tiles).map_err(anyhow::Error::msg)?;
            // Pages carry no slot, so they move to any slot unchanged.
            let pages = material::tiled::virtual_part(&raw);
            let virtual_edge = material::tiled::check_pages(
                &material::tiled::stream_pages(&raw).map_err(anyhow::Error::msg)?,
                tiles[0].flags,
            )
            .map_err(anyhow::Error::msg)?;
            let flags = tiles[0].flags;
            let coverage = if flags & material::ALPHA != 0 {
                let tile = tiles[0].decode().map_err(anyhow::Error::msg)?;
                Some(material::mean_coverage(&tile.color))
            } else { None };
            let mut bytes = vec![];
            for tile in tiles {
                ensure!(
                    tile.flags & material::MODEL != 0,
                    "invalid model surface"
                );
                let start = bytes.len();
                bytes.extend_from_slice(tile.bytes);
                bytes[start + 4..start + 8].copy_from_slice(&slot.to_le_bytes());
            }
            bytes.extend_from_slice(pages);
            materials.push((
                material::Layer {
                    detail_edge,
                    virtual_edge,
                    id: format!("{name}/{layer}"),
                    digest: Some(key),
                    slot,
                    flags,
                    average: None,
                    coverage,
                    ..Default::default()
                },
                bytes,
            ));
        }
        let mut asset = data.imported;
        asset.compact_morphs().map_err(anyhow::Error::msg)
            .with_context(|| format!("packing blend shapes on Visual asset {name:?}"))?;
        for piece in &mut asset.model.pieces {
            for slot in [
                &mut piece.material.texture,
                &mut piece.material.emissive_map,
                &mut piece.material.relief_map,
                &mut piece.material.layer_map,
                &mut piece.material.stretched_map,
                &mut piece.material.compressed_map,
            ]
            .into_iter()
            .flatten()
            {
                *slot = *remap
                    .get(*slot as usize)
                    .context("missing material layer")?
            }
            // Models share pooled layers. One hint is enough for a layer.
            if std::mem::take(&mut piece.material.load_early) {
                let maps = [
                    piece.material.texture,
                    piece.material.emissive_map,
                    piece.material.relief_map,
                    piece.material.layer_map,
                    piece.material.stretched_map,
                    piece.material.compressed_map,
                ];
                for (layer, _) in &mut materials {
                    layer.load_early |= maps.contains(&Some(layer.slot));
                }
            }
            // A relief map belongs to the colour layer it lies under. The
            // player finds it, and the height range, through that layer.
            if let (Some(base), Some(relief)) = (piece.material.texture, piece.material.relief_map) {
                let height = (piece.material.height > 0.).then_some(piece.material.height);
                let (layer, _) = materials
                    .iter_mut()
                    .find(|(l, _)| l.slot == base)
                    .context("missing material layer")?;
                ensure!(
                    layer.relief.is_none_or(|r| r == relief) && (layer.relief.is_none() || layer.height == height),
                    "Visual asset {name:?} lays two relief maps or heights under one colour map. Give the materials distinct colour maps, or the same skinMapEdge on skin that shares one"
                );
                layer.relief = Some(relief);
                layer.height = height;
                // A second layer belongs to the colour layer as its mask does.
                let second = piece.material.layer_map.map(|l| (l, piece.material.layer_edge));
                ensure!(
                    layer.layer.is_none() || layer.layer.zip(layer.layer_edge) == second,
                    "Visual asset {name:?} lays two second layers under one colour map. Give the materials distinct colour maps"
                );
                layer.layer = second.map(|(l, _)| l);
                layer.layer_edge = second.map(|(_, e)| e);
                // So do skin's wrinkle maps, laid by the relief's regions.
                let wrinkles = (piece.material.stretched_map, piece.material.compressed_map);
                ensure!(
                    layer.stretched.is_none() && layer.compressed.is_none() || (layer.stretched, layer.compressed) == wrinkles,
                    "Visual asset {name:?} lays two sets of wrinkle maps under one colour map. Give the materials distinct colour maps"
                );
                (layer.stretched, layer.compressed) = wrinkles;
            }
        }
        asset.model.source = name.clone();
        contributors.push(AssetContribution {
            name: name.clone(),
            stream_vertices: asset.stream.vertices.len(),
            detail_vertices: asset.detail.vertices.len(),
            stream_indices: asset.stream.indices.len(),
            detail_indices: asset.detail.indices.len(),
        });
        deltas += asset.stream.deltas.len() + asset.detail.deltas.len();
        keys += asset.stream.keys.len();
        check_records(&name, deltas, keys, p.budgets().is_native())?;
        models.insert(name.clone(), asset);
    }
    let usage = geometry_report(geom, &contributors);
    let stream_v: usize = contributors.iter().map(|c| c.stream_vertices).sum();
    let detail_v: usize = contributors.iter().map(|c| c.detail_vertices).sum();
    let stream_i: usize = contributors.iter().map(|c| c.stream_indices).sum();
    let detail_i: usize = contributors.iter().map(|c| c.detail_indices).sum();
    let vertices = stream_v + detail_v;
    let indices = stream_i + detail_i;
    if vertices > geom.vertices || indices > geom.indices {
        let mut failed = Vec::new();
        if vertices > geom.vertices {
            failed.push(format!(
                "geometry.vertices: {vertices} (stream {stream_v} + detail {detail_v}) > limit {} (+{} over)",
                geom.vertices,
                vertices - geom.vertices
            ));
        }
        if indices > geom.indices {
            failed.push(format!(
                "geometry.indices: {indices} (stream {stream_i} + detail {detail_i}) > limit {} (+{} over)",
                geom.indices,
                indices - geom.indices
            ));
        }
        let mut by_size = contributors;
        by_size.sort_by(|a, b| {
            let ka = if vertices > geom.vertices { a.vertices() } else { a.indices() };
            let kb = if vertices > geom.vertices { b.vertices() } else { b.indices() };
            kb.cmp(&ka).then_with(|| a.name.cmp(&b.name))
        });
        let top = by_size
            .into_iter()
            .take(5)
            .map(|c| format!("{} ({}v/{}i)", c.name, c.vertices(), c.indices()))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "model geometry exceeds project capacity [{}]. Largest contributors: {top}. Raise game.budgets.geometry or enable clustered streaming on dense models.",
            failed.join("; ")
        );
    }
    Ok(ProjectModels { models, materials, usage })
}
