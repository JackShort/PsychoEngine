//! A projection policy belongs to one renderer slot, never to a particle.
//! Preserve the committed guest ABI and publish an optional immutable GPU table.
use super::*;
#[cfg(feature = "author")]
use base64::{Engine, engine::general_purpose::STANDARD};

const LIMIT: usize = 8;
const WORDS: usize = EMITTERS * (1 + LIMIT);
pub(super) const BYTES: usize = WORDS * 4;

pub(super) struct Filter {
    marker: u32,
    ids: [u32; LIMIT],
}
pub(super) fn parse(rule: &Value) -> Check<Filter> {
    fields(rule, "version mode ids")?;
    if rule["version"] != 1 {
        return Err("version must be 1".into());
    }
    let marker = match string(rule, "mode")? {
        "allow" => 1,
        "deny" => 2,
        _ => return Err("mode must be allow or deny".into()),
    };
    let mut ids = [0u32; LIMIT];
    let list = arr(rule, "ids", 1, LIMIT)?;
    for (i, item) in list.iter().enumerate() {
        // view.buffer emits integer-valued samples as doubles. Every u32
        // is exact in f64. Never narrow sampled IDs through an f32.
        let id = item
            .as_f64()
            .filter(|&n| (1.0..=f64::from(u32::MAX)).contains(&n) && n.fract() == 0.0)
            .map(|n| n as u32)
            .ok_or_else(|| format!("ids[{i}] must be a positive u32 materialIds value"))?;
        if ids[..i].contains(&id) {
            return Err(format!("ids[{i}] duplicates {id}"));
        }
        ids[i] = id;
    }
    ids[..list.len()].sort_unstable();
    Ok(Filter { marker, ids })
}

impl Filter {
    pub(super) fn describe(&self, i: usize) -> Value {
        let n = self.ids.partition_point(|&id| id > 0);
        json!({"version":1,"mode":if self.marker==1{"allow"}else{"deny"},"ids":&self.ids[..n],
            "signal":"@materialIds","marker":self.marker,"markerOffset":4*i,"idsOffset":4*(EMITTERS+i*LIMIT)})
    }
}

fn table(s: &System) -> [u32; WORDS] {
    // Four vec4u markers followed by two vec4u ID vectors per emitter.
    let mut values = [0u32; WORDS];
    for (&i, f) in &s.surfaces {
        values[i] = f.marker;
        let base = EMITTERS + i * LIMIT;
        values[base..base + LIMIT].copy_from_slice(&f.ids);
    }
    values
}

pub(super) fn product(s: &System, report: &mut Value, products: &mut Vec<Product>) {
    if s.surfaces.is_empty() {
        return;
    }
    let bytes: Vec<_> = table(s).into_iter().flat_map(u32::to_le_bytes).collect();
    report["graphics"]["surfaces"] = json!({"product":"surfaces","bytes":bytes.len(),
        "sha256":crate::sha256::hex(&bytes),
        "emitters":s.surfaces.keys().map(|&i|&s.names[i]).collect::<Vec<_>>(),
        "stage":"decal projection","signal":"@materialIds"});
    products.push(Product::new("surfaces", RAW, bytes));
}

pub(super) fn request() -> Value {
    json!({"plugin":"vfx","resource":"surfaces","x":0,"y":0,"width":BYTES,"height":1})
}

#[cfg(feature = "author")]
pub(super) fn observe(s: &System, c: &Value, tick: u32, frame: u32, live: bool) -> Check<Value> {
    if let Some(reason) = c["unavailable"].as_str() {
        return Ok(json!({"unavailable":reason}));
    }
    let values = if live {
        if c["tick"] != tick
            || c["gpuFrame"] != frame
            || c["x"] != 0
            || c["y"] != 0
            || c["width"] != BYTES
            || c["height"] != 1
            || c["bytes"] != BYTES
            || c["encoding"] != "base64"
            || c["byteOrder"] != "little"
        {
            return Err(
                "expected a complete little-endian surfaces table from this frame and tick".into(),
            );
        }
        let data = string(c, "data")?;
        if data.len() != BYTES * 4 / 3 {
            return Err("wrong surfaces readback length".into());
        }
        let raw = STANDARD.decode(data).map_err(|_| "bad surfaces bytes")?;
        if raw.len() != BYTES {
            return Err("truncated surfaces readback".into());
        }
        raw.chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect::<Vec<_>>()
    } else {
        if c["tick"] != tick
            || c["frame"] != frame
            || c["offset"] != 0
            || c["words"].as_array().is_none_or(|v| v.len() != WORDS)
        {
            return Err("expected 144 surface words from this frame and tick".into());
        }
        serde_json::from_value(c["words"].clone()).map_err(|_| "invalid surface words")?
    };
    if values != table(s) {
        return Err("GPU material filter markers or IDs differ from this plan".into());
    }
    Ok(
        json!({"frame":frame,"tick":tick,"bytes":BYTES,"markers":&values[..EMITTERS],
        "filters":s.surfaces.iter().map(|(&i,f)|(&s.names[i],f.describe(i))).collect::<BTreeMap<_,_>>(),
        "scope":"verified receiver policies only. Positive-weight coverage comes from a matching draw measurement."}),
    )
}
