//! A checked, opt-in model subset for simulation. The renderer can stream
//! geometry independently. A headless and a Web run receive identical keys.
//!
//! Version 1 holds the keys of the model file. Version 2 holds packed clips,
//! which differ from them a little. Only a new pin writes it, so a recording
//! of a game with an older pin keeps its poses.
use crate::Result;
use crate::visual::evaluator::{Key, NATIVE_MAX_KEYS, Rig, Tracks};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::Mat4;
use serde_json::Value;
#[cfg(any(feature = "compiler", test))]
use serde_json::json;

pub const FIELD: &str = "poseBinding";
pub const MAX_KEYS_BYTES: usize = 2 * 1024 * 1024 * 1024;
pub const MAX_RIG_BYTES: usize = 512 * 1024 * 1024;
#[cfg(target_pointer_width = "64")]
pub const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024 * 1024;
#[cfg(not(target_pointer_width = "64"))]
pub const MAX_TOTAL_BYTES: usize = usize::MAX;

pub struct Data {
    pub rig: Rig,
    pub tracks: Tracks,
    pub correction: Option<[f32; 16]>,
    pub mesh: [u32; 8],
    pub cost: usize,
}

pub fn words(mesh_id: &str) -> Result<[u32; 8]> {
    let hash =
        blake3::Hash::from_hex(mesh_id).map_err(|_| "meshId expects a 32-byte BLAKE3 digest")?;
    if hash.to_hex().as_str() != mesh_id {
        return Err("meshId expects lowercase hexadecimal".into());
    }
    Ok(std::array::from_fn(|i| {
        let bytes = &hash.as_bytes()[4 * i..4 * i + 4];
        u32::from_le_bytes(bytes.try_into().unwrap())
    }))
}

fn check_sizes(rig_bytes: usize, keys_bytes: usize) -> Result<()> {
    if rig_bytes > MAX_RIG_BYTES || keys_bytes > MAX_KEYS_BYTES {
        return Err(format!(
            "pose binding exceeds {MAX_RIG_BYTES} bytes of rig or {MAX_KEYS_BYTES} bytes of animation keys"
        ));
    }
    Ok(())
}

/// Pin clips that were packed after `rig_id` was taken from the exact keys.
/// The binding still names the model file by that ID, and `packedId` covers
/// what the simulation reads.
#[cfg(any(feature = "compiler", test))]
pub fn encode_packed(
    asset: &crate::Asset,
    mesh_id: &str,
    rig_id: &str,
    rig: &Rig,
    tracks: &Tracks,
    correction: Option<[f32; 16]>,
) -> Result<Value> {
    let mut out = encode(asset, mesh_id, rig, tracks, correction)?;
    if !tracks.packed.is_empty() {
        let data = bytemuck::cast_slice(&tracks.packed);
        check_sizes(0, data.len())?;
        out["version"] = json!(2);
        out["packedId"] = out["rigId"].take();
        out["rigId"] = json!(rig_id);
        out["packed"] = json!(STANDARD.encode(data));
    }
    Ok(out)
}

/// The trusted cooker supplies the full mesh identity and all source-local
/// offsets, before GPU catalogs concatenate streams and relocate channels.
#[cfg(any(feature = "compiler", test))]
pub fn encode<'k>(
    asset: &crate::Asset,
    mesh_id: &str,
    rig: &Rig,
    keys: impl Into<crate::visual::evaluator::Keys<'k>>,
    correction: Option<[f32; 16]>,
) -> Result<Value> {
    let keys = keys.into();
    words(mesh_id)?;
    rig.validate(keys)?;
    if rig.nodes.is_empty() {
        return Err("this model has no authored rig nodes".into());
    }
    let bytes = serde_json::to_vec(rig).map_err(|e| e.to_string())?;
    let data = bytemuck::cast_slice(keys.exact);
    check_sizes(bytes.len(), data.len())?;
    Ok(json!({
        "version": 1,
        "sourceDigest": asset.digest,
        "meshId": mesh_id,
        "rigId": rig.rig_id(keys, correction),
        "correction": correction,
        "rig": STANDARD.encode(bytes),
        "keys": STANDARD.encode(data),
    }))
}

/// Names of the rig nodes in a binding. Unnamed nodes are left out.
#[cfg(any(feature = "compiler", test))]
pub fn node_names(binding: &Value) -> Result<std::collections::BTreeSet<String>> {
    let rig: Rig = crate::parse_json_slice(&blob(binding, "rig", MAX_RIG_BYTES, &mut 0)?)
        .map_err(|e| format!("invalid pose rig: {e}"))?;
    Ok(rig.nodes.into_iter().map(|n| n.name).filter(|n| !n.is_empty()).collect())
}

fn blob(v: &Value, name: &str, max: usize, total: &mut usize) -> Result<Vec<u8>> {
    let text = v[name]
        .as_str()
        .ok_or_else(|| format!("pose binding needs {name}"))?;
    if text.len() > max.div_ceil(3).saturating_mul(4)
        || text.len() > MAX_TOTAL_BYTES.saturating_sub(*total)
    {
        return Err(format!(
            "pose binding {name} exceeds {max} bytes, or {MAX_TOTAL_BYTES} bytes in the scene"
        ));
    }
    *total = total.saturating_add(text.len());
    let decoded = STANDARD
        .decode(text)
        .map_err(|_| format!("invalid pose binding {name} encoding"))?;
    if decoded.len() > max {
        return Err(format!("pose binding {name} is too large"));
    }
    Ok(decoded)
}

fn records<T: bytemuck::Pod>(bytes: &[u8]) -> Vec<T> {
    bytes.chunks_exact(size_of::<T>()).map(bytemuck::pod_read_unaligned).collect()
}

impl Data {
    pub fn load(asset: &crate::Asset, total: &mut usize) -> Result<Self> {
        let v = &asset.settings[FIELD];
        let packed = v["version"] == 2;
        if !packed && v["version"] != 1 || v["sourceDigest"] != asset.digest {
            return Err("stale pose binding source. Re-bind pose data on this model".into());
        }
        let mesh = words(v["meshId"].as_str().ok_or("pose binding needs meshId")?)?;
        let correction: Option<[f32; 16]> =
            crate::parse_json_value(&v["correction"]).map_err(|_| "invalid pose correction")?;
        if correction.is_some_and(|c| !Mat4::from_cols_array(&c).is_finite()) {
            return Err("nonfinite pose correction".into());
        }
        let rig_bytes = blob(v, "rig", MAX_RIG_BYTES, total)?;
        let rig: Rig =
            crate::parse_json_slice(&rig_bytes).map_err(|e| format!("invalid pose rig: {e}"))?;
        let bytes = blob(v, "keys", MAX_KEYS_BYTES, total)?;
        check_sizes(rig_bytes.len(), bytes.len())?;
        if !bytes.len().is_multiple_of(size_of::<Key>())
            || bytes.len() / size_of::<Key>() > NATIVE_MAX_KEYS
        {
            return Err("invalid pose key count".into());
        }
        let mut tracks = Tracks { exact: records(&bytes), packed: vec![] };
        if packed {
            let words = blob(v, "packed", MAX_KEYS_BYTES, total)?;
            if words.is_empty() || !words.len().is_multiple_of(4) {
                return Err("invalid packed clip size in the pose binding".into());
            }
            tracks.packed = records(&words);
        }
        if tracks
            .exact
            .iter()
            .any(|k| !k.time.is_finite() || k.value.iter().any(|x| !x.is_finite()))
        {
            return Err("nonfinite pose key".into());
        }
        rig.validate(&tracks)?;
        let own = &v[if packed { "packedId" } else { "rigId" }];
        if rig.nodes.is_empty() || *own != rig.rig_id(&tracks, correction) {
            return Err("pose binding rig digest mismatch".into());
        }
        let channels = (0..rig.clips.len())
            .map(|i| rig.track_count(i, (&tracks).into()))
            .max()
            .unwrap_or(0);
        let cost = rig.nodes.len() + rig.joint_count() + rig.morph_count() + channels;
        Ok(Self {
            rig,
            tracks,
            correction,
            mesh,
            cost,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::evaluator::{Pose, packed::tests};

    fn model() -> crate::Asset {
        let digest = blake3::hash(b"model").to_hex().to_string();
        serde_json::from_value(json!({"format":"model","digest":digest,"source":"test","license":"CC0",
            "author":"test","distribute":true,"bytes":1,"settings":{}}))
        .unwrap()
    }

    #[test]
    fn an_exact_pin_stays_version_one_and_a_packed_pin_is_checked() {
        let (rig, keys) = tests::figure();
        let mut asset = model();
        let mesh = asset.digest.clone();
        let exact = rig.rig_id(&keys, None);
        // Clips that stay exact are pinned as before.
        let plain = Tracks { exact: keys.clone(), packed: vec![] };
        let old = encode_packed(&asset, &mesh, &exact, &rig, &plain, None).unwrap();
        assert_eq!(old, encode(&asset, &mesh, &rig, &keys, None).unwrap());
        assert_eq!((old["version"].as_u64(), old["rigId"].as_str()), (Some(1), Some(exact.as_str())));
        asset.settings[FIELD] = old;
        let data = Data::load(&asset, &mut 0).unwrap();
        assert_eq!(bytemuck::cast_slice::<_, u8>(&data.tracks.exact), bytemuck::cast_slice::<_, u8>(&keys));

        let (small, words) = tests::pack(&rig, &keys, 12);
        let tracks = Tracks { exact: vec![], packed: words };
        asset.settings[FIELD] = encode_packed(&asset, &mesh, &exact, &small, &tracks, None).unwrap();
        let pin = asset.settings[FIELD].clone();
        assert_eq!((pin["version"].as_u64(), pin["rigId"].as_str()), (Some(2), Some(exact.as_str())));
        let data = Data::load(&asset, &mut 0).unwrap();
        let (mut a, mut b) = (Pose::default(), Pose::default());
        small.sample(&tracks, Some(0), 0.4, false, &mut a);
        data.rig.sample(&data.tracks, Some(0), 0.4, false, &mut b);
        assert_eq!(a.world, b.world);

        // One changed bit of the samples, or a pin of an unknown version.
        let mut changed = tracks.packed.clone();
        *changed.iter_mut().rev().nth(1).unwrap() ^= 1;
        let bits = STANDARD.encode(bytemuck::cast_slice::<_, u8>(&changed));
        for (field, value) in [("packed", json!(bits)), ("packed", json!("")), ("version", json!(3)), ("version", json!(1))] {
            asset.settings[FIELD] = pin.clone();
            asset.settings[FIELD][field] = value;
            assert!(Data::load(&asset, &mut 0).is_err(), "{field}");
        }
    }
}
