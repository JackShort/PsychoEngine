//! Hot patch identity crosses the wire independently of the transport.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn digest(value: &Value) -> String {
    let content = |field: &str| match value.get(field) {
        Some(v) if v.is_object() || v.is_array() => v.clone(),
        _ => json!({}),
    };
    let payload = json!({
        "patchId": value["patchId"],
        "version": value["version"],
        "applyTick": value["applyTick"],
        "scriptSha256": value["scriptSha256"],
        "tuning": content("tuning"),
        "tables": content("tables"),
    });
    sha256_hex(canonical_json(&payload).as_bytes())
}

/// Canonical JSON formatter matching JavaScript `JSON.stringify` with sorted object keys
/// and integer-valued float normalization so Rust and JS compute byte-identical SHA-256 digests.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0 {
                    out.push_str(&(f as i64).to_string());
                } else {
                    out.push_str(&serde_json::to_string(n).unwrap_or_else(|_| "0".into()));
                }
            } else {
                out.push('0');
            }
        }
        Value::String(s) => {
            out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()));
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (idx, k) in keys.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()));
                out.push(':');
                write_canonical(&map[k], out);
            }
            out.push('}');
        }
    }
}
