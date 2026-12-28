//! A projected replica stores only what its seat received. Decode all
//! variable-length fields before publishing the new tables, so a truncated
//! datagram cannot replace or corrupt a valid baseline.
use super::wire::*;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mirror {
    qpos: [i32; 3],
    at: [f64; 3],
    rotation: [f32; 4],
    scale: [f64; 3],
    visible: bool,
    clip: String,
    seconds: f64,
    tint: [f64; 3],
    emission: f64,
    opacity: f64,
    parent_net_id: u32,
    components: Value,
}

impl Default for Mirror {
    fn default() -> Self {
        Self {
            qpos: [0; 3],
            at: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            visible: true,
            clip: String::new(),
            seconds: 0.,
            tint: [1.; 3],
            emission: 1.,
            opacity: 1.,
            parent_net_id: 0,
            components: json!({}),
        }
    }
}

pub fn pieces(value: &Value) -> Option<Value> {
    let decoded = decode_quantized_pieces(value)?;
    if decoded.joints.is_empty() {
        return None;
    }
    let floats: Vec<f32> = decoded.joints.iter().flat_map(|m| m.to_cols_array()).collect();
    Some(json!({"version":decoded.version,"count":decoded.joints.len(),"joints":floats}))
}

impl Mirror {
    fn apply(&mut self, d: BinaryEntityDelta) -> Result<()> {
        let mask = d.field_mask;
        if mask & BIT_POS != 0 {
            if mask & BIT_POS_DELTA != 0 {
                for (value, delta) in self.qpos.iter_mut().zip(d.pos) {
                    *value = value.checked_add(delta).ok_or_else(|| anyhow::anyhow!("BIT_POS_DELTA overflowed i32"))?;
                }
            } else {
                self.qpos = d.pos;
            }
            self.at = self.qpos.map(|v| f64::from(v) / 1000.);
        }
        if mask & BIT_ROT != 0 {
            self.rotation = unpack_quat_smallest_three(d.rot);
        }
        if mask & BIT_SCALE != 0 {
            self.scale = d.scale.map(|v| f64::from(v) / 1000.);
        }
        if mask & BIT_VIS != 0 {
            self.visible = d.visible;
        }
        if mask & BIT_ANIM != 0 {
            self.clip = d.clip;
            self.seconds = f64::from(d.seconds_ms) / 1000.;
        }
        if mask & BIT_STYLE != 0 {
            self.tint = d.tint.map(|v| f64::from(v) / 255.);
            self.emission = f64::from(d.emission) / 256.;
            self.opacity = f64::from(d.opacity) / 255.;
        }
        if mask & BIT_PARENT != 0 {
            self.parent_net_id = d.parent_net_id;
        }
        if let Some(raw) = d.components_json {
            self.components = serde_json::from_slice(&raw)?;
        }
        Ok(())
    }

    fn entity(&self, id: &str, net_id: u32, parent: Option<&String>) -> Value {
        let mut out = json!({
            "id":id,"netId":net_id,"parent":parent,"at":self.at,"rotation":self.rotation,
            "scale":self.scale,"visible":self.visible,"clip":(!self.clip.is_empty()).then_some(&self.clip),
            "seconds":self.seconds,"tint":self.tint,"emission":self.emission,"opacity":self.opacity,
            "components":self.components
        });
        if let Some(p) = self.components.get("_pieces").and_then(pieces) {
            out["pieces"] = p;
        }
        out
    }
}

#[derive(Default)]
pub struct Replica {
    names: BTreeMap<u32, String>,
    bodies: BTreeMap<u32, Mirror>,
}

impl Replica {
    pub fn seeded(names: &str, bodies: &str) -> Result<Self> {
        let names: Vec<(u32, String)> = serde_json::from_str(names)?;
        let bodies: Vec<(u32, Mirror)> = serde_json::from_str(bodies)?;
        Ok(Self { names: names.into_iter().collect(), bodies: bodies.into_iter().collect() })
    }

    pub fn decode(&mut self, bytes: &[u8]) -> Result<String> {
        ensure!(
            bytes.len() >= 3 && bytes[0] == BINARY_MAGIC && bytes[1] == BINARY_VERSION,
            "Unsupported 0xB1 binary delta header"
        );
        let f = decode_delta(bytes)?;
        let baseline = f.flags & FLAG_BASELINE != 0;
        let projected = f.flags & FLAG_PROJECTED != 0;
        let mut frame = json!({
            "binary":true, "mode":if projected {"projected"} else {"lockstep"}, "projected":projected,
            "baseline":baseline,"rewound":f.flags&FLAG_REWOUND!=0,
            "from":f.from_tick,"to":f.to_tick,"serverTick":f.server_tick,"ack":f.ack,
            "next":f.next_seq,"seat":(f.seat!=255).then_some(f.seat),"generation":f.generation,"digest":f.digest
        });
        if let Some(seq) = f.ack_seq {
            frame["ackSeq"] = json!(seq);
            frame["lastAckSeq"] = json!(seq);
            frame["ackTick"] = json!(f.ack_tick);
        }
        if let Some(raw) = f.state_json {
            frame["state"] = serde_json::from_slice(&raw)?;
        }
        if let Some(raw) = f.clock_json {
            frame["clock"] = serde_json::from_slice(&raw)?;
        }
        if !f.events.is_empty() {
            frame["events"] = Value::Array(
                f.events.into_iter().map(|e| json!({"tick":e.tick,"id":e.id,"kind":e.kind,"detail":e.detail})).collect(),
            );
        }
        if !f.commits.is_empty() {
            let mut commits = Vec::with_capacity(f.commits.len());
            for c in f.commits {
                let commands = c.commands.iter().map(serde_json::to_string).collect::<std::result::Result<Vec<_>, _>>()?;
                commits.push(json!({"tick":c.tick,"digest":c.digest,"commands":commands,"events":c.events}));
            }
            frame["commits"] = Value::Array(commits);
        }
        let added: BTreeMap<u32, String> = f.names.iter().cloned().collect();
        let name = |id: &u32| added.get(id).or_else(|| self.names.get(id));
        let mut changed = BTreeMap::<u32, Mirror>::new();
        let mut entities = Vec::with_capacity(f.entities.len());
        for item in f.entities {
            let id = item.net_id;
            let current = changed
                .entry(id)
                .or_insert_with(|| if baseline { Mirror::default() } else { self.bodies.get(&id).cloned().unwrap_or_default() });
            current.apply(item)?;
            let label = name(&id).cloned().unwrap_or_else(|| format!("#{id}"));
            let parent = (current.parent_net_id != 0).then(|| name(&current.parent_net_id)).flatten();
            entities.push(current.entity(&label, id, parent));
        }
        frame["entities"] = Value::Array(entities);
        frame["removed"] = Value::Array(f.removed.iter().filter_map(name).map(|v| json!(v)).collect());
        // Expose changed entries for callers of the public SDK's diagnostic
        // maps. The engine always owns and advances the actual baseline.
        let mirrors = changed.iter().collect::<Vec<_>>();
        let answer = json!({"frame":frame,"names":f.names,"changed":mirrors,"removed":f.removed}).to_string();
        if baseline {
            self.bodies.clear();
        }
        self.names.extend(added);
        self.bodies.extend(changed);
        for id in f.removed {
            self.bodies.remove(&id);
        }
        Ok(answer)
    }
}
