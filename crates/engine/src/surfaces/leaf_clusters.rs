//! Bake one shared cluster of real leaves into a spare material layer.
//! A negative card marker selects the layer while retaining the parent
//! kind, UVs, coverage, wind, shadows and material diagnostics.

use anyhow::{Context, Result, bail, ensure};
use art::{
    Mesh, Vec3, Vertex,
    material::{self, Layer},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use world::{Asset, Project};

#[cfg(test)]
mod tests;
mod texture;

// New exports can add at most one 64 px initial tile and one array slice.
// Keep the fixed terrain, costume and foliage slots below 24 reserved.
fn free_slot(registry: &BTreeMap<String, Asset>, layers: &[(Layer, Vec<u8>)]) -> Option<u32> {
    let mut occupied = BTreeSet::new();
    for a in registry.values().filter(|v| v.format == "surface") {
        occupied.insert(u32::try_from(a.settings["slot"].as_u64()?).ok()?);
    }
    occupied.extend(layers.iter().map(|(l, _)| l.slot));
    let end = (*occupied.last()?)
        .saturating_add(1)
        .min(material::MAX_LAYERS as u32 - 1)
        // The legacy leaf card marker is a negative signed normal byte.
        .min(i8::MAX as u32);
    // An unresolved prototype binding cannot become an alias by accident.
    for a in registry.values().filter(|v| v.format == "prototype") {
        for p in a.settings["parts"].as_array().into_iter().flatten() {
            if let Some(slot) = p["slot"].as_u64().filter(|&s| s < 32) {
                occupied.insert(slot as u32);
            }
        }
    }
    (24..=end).find(|i| !occupied.contains(i))
}

// Measurements use imported, post-transform geometry. The expand hint
// alone does not prove that the two meshes contain repeated quads.
fn cards(m: &Mesh, kind: u8) -> Option<(usize, f64)> {
    let mut half: Option<(u8, [u32; 3])> = None;
    let mut used = vec![false; m.verts.len()];
    let mut uv = [None; 4];
    let mut area = 0.;
    let mut count = 0;
    for f in m.indices.chunks_exact(3) {
        let face = [
            m.verts.get(f[0] as usize)?,
            m.verts.get(f[1] as usize)?,
            m.verts.get(f[2] as usize)?,
        ];
        if !face.iter().any(|v| v.finish[2] == kind) {
            continue;
        }
        let mut mask = 0u8;
        for v in face {
            if v.finish[2] != kind || v.finish[3] > 1 || v.normal[3] != 0 {
                return None;
            }
            let [u, t] = v.uv;
            if u.min(u16::MAX - u) > 6553 || t.min(u16::MAX - t) > 10486 {
                return None;
            }
            let corner = usize::from(u > 32767) + 2 * usize::from(t > 32767);
            if *uv[corner].get_or_insert(v.uv) != v.uv {
                return None;
            }
            mask |= 1 << corner;
        }
        if mask.count_ones() != 3 {
            return None;
        }
        if let Some((a, prev)) = half.take() {
            if !matches!(mask & a, 0b0110 | 0b1001)
                || f.iter().filter(|i| prev.contains(i)).count() != 2
            {
                return None;
            }
            for &i in prev.iter().chain(f.iter().filter(|i| !prev.contains(i))) {
                if std::mem::replace(&mut used[i as usize], true) {
                    return None;
                }
            }
            count += 1;
        } else {
            half = Some((mask, [f[0], f[1], f[2]]))
        }
        let [a, b, c] = face.map(|v| Vec3::from_array(v.pos));
        let size = (b - a).cross(c - a).length();
        if size <= 0. || !size.is_finite() {
            return None;
        }
        area += f64::from(size);
    }
    if count == 0 || half.is_some() {
        return None;
    }
    Some((count, area / count as f64))
}

fn enlarged(low: &Mesh, high: &Mesh, kind: u8) -> bool {
    let Some((parents, a)) = cards(low, kind) else {
        return false;
    };
    let Some((leaves, b)) = cards(high, kind) else {
        return false;
    };
    parents >= 16 && leaves >= 5 * parents && (5.76..=16.).contains(&(a / b))
}

fn stamp(output: &mut [Vertex], kind: u8, slot: u32) {
    for v in output.iter_mut().filter(|v| v.finish[2] == kind) {
        v.normal[3] = -(slot as i8);
    }
}

fn enabled(part: &Value) -> Result<Option<bool>> {
    match part.get("leafClusters") {
        None => Ok((part["leaves"] == true).then_some(false)),
        Some(Value::Bool(false)) => Ok(None),
        Some(Value::Bool(true)) => {
            ensure!(
                part["leaves"] == true,
                "leafClusters requires a leaf material"
            );
            Ok(Some(true))
        }
        _ => bail!("parts[].leafClusters must be a boolean"),
    }
}

/// Reproduce the candidate from a verified surface blob. The level-local
/// destination slot is not part of the identity. No mesh or project changes.
pub(crate) fn fingerprints(id: &str, asset: &Asset, data: &[u8]) -> Result<Vec<Value>> {
    if asset.format != "surface" || !asset.distribute {
        return Ok(vec![]);
    }
    let source = asset.settings["slot"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .context("surface has no source slot")?;
    let Some((layer, packet)) = texture::prepare(data, source, id, 0)? else {
        return Ok(vec![]);
    };
    let tiles = material::parse(&packet).map_err(anyhow::Error::msg)?;
    let mut tiers = Vec::with_capacity(tiles.len());
    for tile in tiles {
        ensure!(tile.slot == 0, "expected a normalized material packet");
        tiers.push(serde_json::json!({
            "edge": tile.edge,
            "bytes": tile.bytes.len(),
            "sha256": crate::pack::sha(tile.bytes),
        }));
    }
    Ok(vec![serde_json::json!({
        "kind": "leafClusters", "version": 1, "id": layer.id,
        "sourceId": id, "sourceDigest": asset.digest, "sourceSlot": source,
        "digest": layer.digest, "flags": layer.flags, "tiers": tiers,
    })])
}

/// Keep the source material and mesh records, verification and credits
/// authoritative. Every generated ID is scoped under its source asset.
pub(crate) fn apply(
    root: &Path,
    p: &Project,
    meshes: &mut BTreeMap<String, Mesh>,
    layers: &mut Vec<(Layer, Vec<u8>)>,
) -> Result<()> {
    let mut candidates = Vec::new();
    for (key, asset) in p.assets.iter().filter(|(_, a)| a.format == "prototype") {
        let Some(parts) = asset.settings["parts"].as_array() else {
            continue;
        };
        for part in parts {
            let Some(strict) = enabled(part)? else {
                continue;
            };
            let Some(source) = part["slot"].as_u64().filter(|&v| v < 32).map(|v| v as u32) else {
                ensure!(
                    !strict,
                    "{key}: leafClusters requires a valid material slot"
                );
                continue;
            };
            let unique = parts.iter().filter(|q| q["slot"] == source).count() == 1;
            let low = format!("{key}~base");
            let cards = unique
                && meshes
                    .get(&low)
                    .zip(meshes.get(key))
                    .is_some_and(|(a, b)| enlarged(a, b, 32 + source as u8));
            if !cards {
                ensure!(
                    !strict,
                    "{key}: leafClusters needs independent enlarged crown cards at slot {source}"
                );
                continue;
            }
            let mut maps = p
                .assets
                .iter()
                .filter(|(_, a)| a.format == "surface" && a.settings["slot"] == source);
            let map = maps
                .next()
                .filter(|(_, a)| a.distribute && asset.distribute);
            let Some((id, surface)) =
                map.filter(|_| maps.next().is_none() && !crate::assets::users(p, key).is_empty())
            else {
                ensure!(
                    !strict,
                    "{key}: leafClusters needs a credited, distributable pair of mesh and leaf surface at slot {source}"
                );
                continue;
            };
            candidates.push((strict, low, source, id, surface));
        }
    }
    if candidates.is_empty() {
        return Ok(());
    }
    // An explicit request has priority, then stable asset and part order.
    candidates.sort_by_key(|(strict, ..)| !*strict);
    let Some(slot) = free_slot(&p.assets, layers) else {
        ensure!(
            !candidates[0].0,
            "leafClusters needs a spare material slot above 23 within one layer of this project"
        );
        return Ok(());
    };
    let mut selected = None;
    let mut attempted = BTreeSet::new();
    for (strict, low, source, id, asset) in candidates {
        // Do not repeatedly decode the same source for shared foliage.
        // Bound work even on an archive full of unrelated cutout sheets.
        if selected.is_none() && attempted.len() < 4 && attempted.insert(source) {
            let bytes = crate::assets::bytes(root, asset)?;
            if let Some(layer) = texture::prepare(&bytes, source, id, slot)? {
                ensure!(
                    !layers.iter().any(|(l, _)| l.id == layer.0.id),
                    "duplicate derived leaf layer {id}"
                );
                layers.push(layer);
                selected = Some(source)
            }
        }
        if selected == Some(source) {
            let output = meshes
                .get_mut(&low)
                .context("missing parent for leaf cluster")?;
            stamp(&mut output.verts, 32 + source as u8, slot);
        } else {
            ensure!(
                !strict,
                "leafClusters supports one distinct centered broadleaf within the tile budget. Could not prepare {id}"
            );
        }
    }
    Ok(())
}
