//! An immutable intermediate contains only validated local geometry, curves,
//! compressed texture levels and rig metadata. There is no live scene import.
use super::*;
use crate::{assets, error::id};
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
        let stream = Stream::read(take(&mut data, coarse)?).map_err(anyhow::Error::msg)?;
        let detail = Stream::read(take(&mut data, high)?).map_err(anyhow::Error::msg)?;
        model.validate(&stream).map_err(anyhow::Error::msg)?;
        model.validate_detail(&detail).map_err(anyhow::Error::msg)?;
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
pub fn describe(file: &str, data: &[u8], settings: &Value) -> Result<Value> {
    Ok(convert(file, data, settings)?.report)
}
pub fn import_local(file: &str, bytes: &[u8], settings: &Value) -> Result<(Vec<u8>, Value)> {
    let package = convert(file, bytes, settings)?;
    Ok((package.encode()?, package.report))
}
pub fn from_fab(root: &Path, p: &mut Project, a: &Value) -> Result<Value> {
    let key = id(a.text("id")?)?;
    let (meta, raw) = surfaces::local_source(root, a.text("digest")?)?;
    let mut settings = a.get("settings").cloned().unwrap_or_else(|| json!({}));
    ensure!(settings.is_object(), "model settings must be an object");
    let (content, mut report) = import_local(meta.text("file")?, &raw, &settings)?;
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
        a.flag("dryRun"),
    )?;
    result["report"] = report;
    result["modifications"] = json!(
        "Triangulation, PBR texture conversion, animation tracks and two levels of detail for real-time rendering."
    );
    Ok(result)
}
pub struct ProjectModels {
    pub models: BTreeMap<String, Imported>,
    pub materials: Vec<(material::Layer, Vec<u8>)>,
}
/// User-authored slots are fixed. Assign only free slots to automatic maps,
/// deduplicating multiple models which share a texture set in deterministic order.
pub fn for_project(root: &Path, p: &Project) -> Result<ProjectModels> {
    let mut used = BTreeSet::new();
    for a in p.assets.values().filter(|a| a.format == "surface") {
        used.insert(a.settings.int("slot", 255)?);
    }
    let mut slots = BTreeMap::new();
    let mut materials = vec![];
    let mut models = BTreeMap::new();
    let mut vertices = 0usize;
    let mut indices = 0usize;
    let mut deltas = 0usize;
    for (name, a) in &p.assets {
        if !matches!(a.format.as_str(), "glb" | "gltf" | "model")
            || !p
                .scene
                .entities
                .iter()
                .any(|e| e.components.visual.as_ref().is_some_and(|v| v.uses(name)))
        {
            continue;
        }
        let bytes = assets::bytes(root, a)?;
        let data = Package::for_asset(a, &bytes)
            .map_err(|e| anyhow::anyhow!("Visual asset {name:?} could not be prepared. {e:#}"))?;
        let mut remap = Vec::new();
        for (layer, raw) in data.maps.into_iter().enumerate() {
            let key = world::digest(&raw);
            if let Some(&n) = slots.get(&key) {
                remap.push(n);
                continue;
            }
            let slot = (0..MAX_TEXTURES as u32)
                .find(|i| !used.contains(i))
                .context("project exceeds 128 unique texture layers")?;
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
                    digest: Some(key.clone()),
                    slot,
                    flags,
                    average: None,
                    coverage,
                    ..Default::default()
                },
                bytes,
            ));
            slots.insert(key, slot);
            remap.push(slot);
            used.insert(slot);
        }
        let mut asset = data.imported;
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
                    "Visual asset {name:?} lays two relief maps or heights under one colour map. Give the materials distinct colour maps"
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
        vertices += asset.stream.vertices.len() + asset.detail.vertices.len();
        indices += asset.stream.indices.len() + asset.detail.indices.len();
        deltas += asset.stream.deltas.len() + asset.detail.deltas.len();
        ensure!(
            deltas <= MAX_MORPH_DELTAS,
            "blend shape geometry exceeds scene capacity"
        );
        ensure!(
            vertices <= art::scene::MAX_VERTICES && indices <= art::scene::MAX_INDICES,
            "model geometry exceeds project capacity"
        );
        models.insert(name.clone(), asset);
    }
    Ok(ProjectModels { models, materials })
}
