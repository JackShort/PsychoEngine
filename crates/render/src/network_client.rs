//! Browser bridge to the host's actual network codec and client-side motion
//! state. There is no authoring runtime, socket or external service here.
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use world::network_view::{datagram, patch, predict, replica, wire};
mod events;
mod link;
mod membership;
mod scene;
mod seat;
mod page;
mod replay;
mod session;
mod view;

fn row(text: &str) -> Result<Value, JsError> {
    serde_json::from_str(text).map_err(|e| JsError::new(&e.to_string()))
}

#[wasm_bindgen]
pub struct NetPredict(predict::Predictor);
#[wasm_bindgen]
impl NetPredict {
    #[wasm_bindgen(constructor)]
    pub fn new(options: &str) -> Result<Self, JsError> {
        Ok(Self(predict::Predictor::new(row(options)?)))
    }
    pub fn command(&mut self, op: &str, text: &str) -> Result<String, JsError> {
        self.0.command(op, row(text)?).map(|v| v.to_string()).map_err(|e| JsError::new(&e))
    }
}

#[wasm_bindgen]
pub struct NetReplica(replica::Replica);
#[wasm_bindgen]
impl NetReplica {
    #[wasm_bindgen(constructor)]
    pub fn new(names: &str, bodies: &str) -> Result<Self, JsError> {
        replica::Replica::seeded(names, bodies).map(Self).map_err(|e| JsError::new(&e.to_string()))
    }
    pub fn decode(&mut self, bytes: &[u8]) -> Result<String, JsError> {
        self.0.decode(bytes).map_err(|e| JsError::new(&e.to_string()))
    }
}

#[wasm_bindgen]
#[derive(Default)]
pub struct NetFrames {
    inbox: datagram::Reassembly,
    fragments: Vec<Vec<u8>>,
}
#[wasm_bindgen]
impl NetFrames {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn split(&mut self, id: u32, frame: &[u8]) -> u32 {
        self.fragments = datagram::split(id, frame, 1000).unwrap_or_default();
        self.fragments.len() as u32
    }
    pub fn part(&self, index: u32) -> Vec<u8> {
        self.fragments.get(index as usize).cloned().unwrap_or_default()
    }
    pub fn accept(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.inbox.accept(bytes).unwrap_or_default()
    }
}

#[wasm_bindgen]
pub fn pe_net_binary(prefix: u32, length: u32) -> bool {
    length >= 3 && prefix == u32::from(wire::BINARY_MAGIC)
}

#[wasm_bindgen]
pub fn pe_net_sha256(bytes: &[u8]) -> String {
    patch::sha256_hex(bytes)
}

fn verify(v: &Value) -> Value {
    let actual = v["digest"].as_str().unwrap_or("");
    let reason = if !v["patchId"].is_string()
        || !["version", "applyTick"].into_iter().all(|k| v[k].as_i64().is_some_and(|n| n.unsigned_abs() <= 9_007_199_254_740_991))
    {
        "malformed_patch"
    } else if actual.len() != 64 {
        "missing_digest"
    } else {
        ""
    };
    if !reason.is_empty() {
        return json!({"ok":false,"reason":reason,"expected":"","actual":actual});
    }
    let expected = patch::digest(v);
    if expected != actual {
        json!({"ok":false,"reason":"digest_mismatch","expected":expected,"actual":actual})
    } else {
        json!({"ok":true,"expected":expected,"actual":actual})
    }
}

#[wasm_bindgen]
pub fn pe_net_query(op: &str, text: &str) -> Result<String, JsError> {
    let v = row(text)?;
    Ok(match op {
        "page" => page::query(&v).to_string(),
        "scene" => scene::query(&v).to_string(),
        "room" => membership::query(&v).to_string(),
        "link" => link::query(&v).to_string(),
        "canonical" => patch::canonical_json(&v),
        "digest" => patch::digest(&v),
        "verify" => verify(&v).to_string(),
        "pieces" => replica::pieces(&v).unwrap_or(Value::Null).to_string(),
        _ => return Err(JsError::new("Unknown network query")),
    })
}
