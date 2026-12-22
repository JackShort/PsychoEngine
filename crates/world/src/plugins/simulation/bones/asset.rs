//! A checked, opt-in model subset for simulation. The renderer can stream
//! geometry independently. A headless and a Web run receive identical keys.
use super::*;
use crate::visual::evaluator::{Key, MAX_KEYS, Rig};
use base64::engine::general_purpose::STANDARD;

pub const FIELD: &str = "poseBinding";
pub const MAX_KEYS_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_RIG_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 1024 * 1024 * 1024;

pub(super) struct Data {
    pub rig: Rig,
    pub actor: Option<crate::visual::ensemble::Animation>,
    pub keys: Vec<Key>,
    pub correction: Option<[f32; 16]>,
    pub mesh: [u32; 8],
    pub flags: Vec<u32>,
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

/// The trusted cooker supplies the full mesh identity and all source-local
/// offsets, before GPU catalogs concatenate streams and relocate channels.
#[cfg(any(feature = "compiler", test))]
pub fn encode(
    asset: &crate::Asset,
    mesh_id: &str,
    rig: &Rig,
    keys: &[Key],
    correction: Option<[f32; 16]>,
) -> Result<Value> {
    words(mesh_id)?;
    rig.validate(keys)?;
    if rig.nodes.is_empty() {
        return Err("this model has no authored rig nodes".into());
    }
    let bytes = serde_json::to_vec(rig).map_err(|e| e.to_string())?;
    let data = bytemuck::cast_slice(keys);
    check_sizes(bytes.len(), data.len())?;
    Ok(json!({
       "version":1,"sourceDigest":asset.digest,"meshId":mesh_id,
       "rigId":rig.rig_id(keys,correction),
       "correction":correction,"rig":STANDARD.encode(bytes),"keys":STANDARD.encode(data),
    }))
}

pub(super) fn blob(v: &Value, name: &str, max: usize, total: &mut usize) -> Result<Vec<u8>> {
    let text = v[name]
        .as_str()
        .ok_or_else(|| format!("pose binding needs {name}"))?;
    if text.len() > max.div_ceil(3) * 4 || text.len() > MAX_TOTAL_BYTES.saturating_sub(*total) {
        return Err(format!("pose binding {name} exceeds {max} bytes, or {MAX_TOTAL_BYTES} bytes in the scene"));
    }
    *total += text.len();
    let decoded = STANDARD
        .decode(text)
        .map_err(|_| format!("invalid pose binding {name} encoding"))?;
    if decoded.len() > max {
        return Err(format!("pose binding {name} is too large"));
    }
    Ok(decoded)
}

impl Data {
    pub(super) fn load(asset: &crate::Asset, total: &mut usize) -> Result<Self> {
        let v = &asset.settings[FIELD];
        if v["version"] != 1 || v["sourceDigest"] != asset.digest {
            return Err(
                "stale pose binding source. Run plugin.animation.bind on this model".into(),
            );
        }
        if asset.format == "actor" {
            return super::actors::load(asset, total);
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
            || bytes.len() / size_of::<Key>() > MAX_KEYS
        {
            return Err("invalid pose key count".into());
        }
        let keys = bytes
            .chunks_exact(size_of::<Key>())
            .map(bytemuck::pod_read_unaligned)
            .collect::<Vec<Key>>();
        if keys
            .iter()
            .any(|k| !k.time.is_finite() || k.value.iter().any(|x| !x.is_finite()))
        {
            return Err("nonfinite pose key".into());
        }
        rig.validate(&keys)?;
        if rig.nodes.is_empty() || v["rigId"] != rig.rig_id(&keys, correction) {
            return Err("pose binding rig digest mismatch".into());
        }
        let mut flags = rig
            .nodes
            .iter()
            .map(|n| {
                if n.matrix.is_some() && n.parent.is_some() && n.name.starts_with("socket.") {
                    wire::BONE_SOCKET
                } else {
                    0
                }
            })
            .collect::<Vec<_>>();
        for &i in rig.skins.iter().flat_map(|s| &s.joints) {
            flags[i] |= wire::BONE_JOINT;
        }
        let channels = rig
            .clips
            .iter()
            .map(|c| c.channels.len())
            .max()
            .unwrap_or(0);
        let cost = rig.nodes.len() + rig.joint_count() + rig.morph_count() + channels;
        Ok(Self {
            rig,
            actor: None,
            keys,
            correction,
            mesh,
            flags,
            cost,
        })
    }
}
