//! Normalized idempotent request signatures for destruction commands.
//! Storing the whole normalized argument tuple avoids lossy digest collisions
//! and canonicalizes `-0.0` to `+0.0`.

use crate::{BitSet, PAYLOAD_WORDS};
use serde_json::Value;

pub type Signature = Vec<u32>;

pub const METHOD_APPLY: u32 = 1;
pub const METHOD_DETACH: u32 = 2;
pub const METHOD_ANCHOR: u32 = 3;
pub const METHOD_CONNECT: u32 = 4;
pub const METHOD_RESTORE: u32 = 5;
pub const METHOD_IMPULSE: u32 = 6;
pub const METHOD_CUE: u32 = 7;
pub const METHOD_RETIRE: u32 = 8;
pub const METHOD_CANCEL: u32 = 9;
pub const METHOD_COMMIT: u32 = 10;
pub const METHOD_ABORT_RESTORE: u32 = 11;

pub fn method_id(name: &str) -> u32 {
    match name {
        "apply" => METHOD_APPLY,
        "detach" => METHOD_DETACH,
        "anchor" => METHOD_ANCHOR,
        "connect" => METHOD_CONNECT,
        "restore" => METHOD_RESTORE,
        "impulse" => METHOD_IMPULSE,
        "cue" => METHOD_CUE,
        "retire" => METHOD_RETIRE,
        "cancel" => METHOD_CANCEL,
        "commit" => METHOD_COMMIT,
        "abortRestore" => METHOD_ABORT_RESTORE,
        _ => 0,
    }
}

pub fn f32_bits(value: f32) -> u32 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

pub fn vec3_bits(v: [f32; 3]) -> [u32; 3] {
    v.map(f32_bits)
}

pub fn arg_u32(args: &Value, key: &str) -> u32 {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0)
}

pub fn arg_bitset(args: &Value, key: &str) -> BitSet {
    args.get(key)
        .and_then(BitSet::from_json)
        .unwrap_or_default()
}

pub fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn arg_f32(args: &Value, key: &str) -> f32 {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

pub fn arg_vec3(args: &Value, key: &str) -> [f32; 3] {
    let Some(arr) = args.get(key).and_then(Value::as_array) else {
        return [0.0; 3];
    };
    if arr.len() != 3 {
        return [0.0; 3];
    }
    let mut out = [0.0f32; 3];
    for (i, v) in arr.iter().enumerate() {
        let Some(x) = v.as_f64().map(|n| n as f32).filter(|n| n.is_finite()) else {
            return [0.0; 3];
        };
        out[i] = x;
    }
    out
}

pub fn signature(method: &str, args: &Value) -> Signature {
    let mut words = vec![0u32; PAYLOAD_WORDS];
    let push_group = |g: &BitSet, words: &mut Vec<u32>| {
        words[0] = g.low_u32();
        if g.words().len() > 1 {
            words.extend_from_slice(&g.words()[1..]);
        }
    };
    match method {
        "apply" => {
            let group = arg_bitset(args, "group");
            words[1] = arg_u32(args, "bond");
            words[2..5].copy_from_slice(&vec3_bits(arg_vec3(args, "point")));
            words[5..8].copy_from_slice(&vec3_bits(arg_vec3(args, "extent")));
            words[8] = u32::from(arg_bool(args, "world"));
            words[9] = arg_u32(args, "shape");
            words[10] = f32_bits(arg_f32(args, "falloff"));
            words[11] = arg_u32(args, "material");
            words[12] = arg_u32(args, "mode");
            words[13] = f32_bits(arg_f32(args, "amount"));
            words[14] = arg_u32(args, "cause");
            words[15] = arg_u32(args, "delay");
            words[16] = arg_u32(args, "duration");
            push_group(&group, &mut words);
        }
        "detach" => {
            let group = arg_bitset(args, "group");
            words[1] = arg_u32(args, "bond");
            words[2] = arg_u32(args, "cause");
            push_group(&group, &mut words);
        }
        "anchor" => {
            let group = arg_bitset(args, "group");
            words[1] = u32::from(arg_bool(args, "release"));
            push_group(&group, &mut words);
        }
        "connect" => {
            words[0] = arg_u32(args, "bond");
        }
        "restore" => {
            let group = arg_bitset(args, "group");
            push_group(&group, &mut words);
        }
        "impulse" => {
            let group = arg_bitset(args, "group");
            words[1..4].copy_from_slice(&vec3_bits(arg_vec3(args, "point")));
            words[4..7].copy_from_slice(&vec3_bits(arg_vec3(args, "vector")));
            push_group(&group, &mut words);
        }
        "cue" => {
            words[0..3].copy_from_slice(&vec3_bits(arg_vec3(args, "point")));
            words[3] = arg_u32(args, "material");
            words[4] = arg_u32(args, "part");
            words[5] = arg_u32(args, "cause");
            words[6] = u32::from(arg_bool(args, "water"));
        }
        "retire" => {
            words[0..3].copy_from_slice(&vec3_bits(arg_vec3(args, "point")));
            words[3..6].copy_from_slice(&vec3_bits(arg_vec3(args, "extent")));
            words[6] = arg_u32(args, "material");
            words[7] = arg_u32(args, "shape");
            words[8] = arg_u32(args, "through");
        }
        "cancel" => {
            words[0] = arg_u32(args, "field");
        }
        _ => {}
    }
    words
}
