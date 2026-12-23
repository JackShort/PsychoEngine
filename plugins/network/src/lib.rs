//! Local authoritative multiplayer. Only a build pin and a journal of public
//! inputs survive a process restart. No caller can install a world snapshot.
use engine::{
    error::{self, Args},
    jobs, pack, project, runner,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::PathBuf,
};
use world::{Action, Command, Project, Recording, Run, State};

pub mod author;
mod authority;
mod codec;
mod config;
mod host;
mod hotpatch;
mod http;
mod journal;
mod lobby;
mod location;
pub mod mesh;
mod pace;
mod package;
mod peer;
mod relay;
mod relay_client;
mod relevancy;
mod rfc6455;
mod room;
pub mod services;
mod shard;
mod slab;
mod datagram;
mod dedicated;
mod standby;
mod stop;
mod tcp;
#[cfg(any(test, feature = "test-hooks"))]
#[cfg_attr(feature = "test-hooks", allow(dead_code))]
mod testing;
#[cfg(feature = "test-hooks")]
pub mod test_hooks {
    use super::*;

    pub struct ScriptedRoom {
        source: Source,
        room: Room,
    }

    impl ScriptedRoom {
        pub fn new(seats: usize, seed: u32) -> Result<Self> {
            let source = testing::scripted_source(testing::AXIS_SCRIPT);
            let mut config = testing::scripted_config(&source, testing::axis_seats(seats));
            config.seed = seed;
            let room = Room::new(config, &source)?;
            Ok(Self { source, room })
        }

        pub fn handshake(&self) -> Value {
            self.room.config.handshake()
        }

        pub fn apply(&mut self, op: &str, args: &Value) -> Result<Value> {
            self.room.apply(&self.source, op, args)
        }

        pub fn tick(&self) -> u32 {
            self.room.tick()
        }

        pub fn server_digest(&self) -> String {
            self.room.server.run.state.digest()
        }

        pub fn overview(&self) -> Value {
            self.room.overview()
        }

        pub fn compare(&self) -> Result<Value> {
            self.room.read("network.compare", "verify", &json!({}))
        }

        pub fn peer_generation(&self, client: &str) -> Option<u32> {
            self.room.peers.get(client).map(|p| p.generation)
        }

        pub fn peer_disconnected(&self, client: &str) -> bool {
            self.room
                .peers
                .get(client)
                .is_some_and(|p| p.status.is_some())
        }

        pub fn seat_owner(&self, seat: usize) -> Option<String> {
            self.room.peers_at(seat).map(|p| p.id.clone())
        }
    }

    pub fn feed_ws_chunks(chunks: &[&[u8]], max_payload: usize, require_masked: bool) -> usize {
        let mut parser = rfc6455::FrameParser::new(max_payload, require_masked);
        let mut frames = 0usize;
        for chunk in chunks {
            parser.push(chunk);
            loop {
                match parser.next_frame() {
                    Ok(Some(_)) => frames += 1,
                    Ok(None) | Err(_) => break,
                }
            }
        }
        frames
    }

    pub fn ws_roundtrip_chunks(
        opcode: u8,
        payload: &[u8],
        chunk_sizes: &[usize],
        masked: bool,
    ) -> Result<(u8, Vec<u8>)> {
        let op = match opcode {
            1 => rfc6455::Opcode::Text,
            2 => rfc6455::Opcode::Binary,
            9 => rfc6455::Opcode::Ping,
            10 => rfc6455::Opcode::Pong,
            _ => rfc6455::Opcode::Binary,
        };
        let mut wire = Vec::new();
        rfc6455::write_frame(&mut wire, op, payload, masked)?;
        let mut parser = rfc6455::FrameParser::new(payload.len().max(64), masked);
        let mut off = 0usize;
        let mut idx = 0usize;
        let mut out = None;
        while off < wire.len() {
            let step = chunk_sizes.get(idx).copied().unwrap_or(wire.len()).max(1);
            let end = (off + step).min(wire.len());
            parser.push(&wire[off..end]);
            off = end;
            idx += 1;
            if let Some(f) = parser.next_frame()? {
                out = Some((f.opcode as u8, f.payload));
            }
        }
        out.ok_or_else(|| anyhow::anyhow!("incomplete websocket frame after all bytes fed"))
    }

    pub fn pack_quat(raw: [f32; 4]) -> u32 {
        slab::pack_quat_smallest_three(raw)
    }

    pub fn unpack_quat(bits: u32) -> [f32; 4] {
        slab::unpack_quat_smallest_three(bits)
    }

    pub fn decode_delta_raw(bytes: &[u8]) -> Result<usize> {
        let f = codec::decode_delta(bytes)?;
        Ok(f.entities.len() + f.removed.len() + f.names.len())
    }

    pub fn compact_seat_input_roundtrip(
        seat: u8,
        sequence: u32,
        tick: u32,
        axes: &BTreeMap<String, i16>,
    ) -> Result<(u8, u32, u32, BTreeMap<String, i16>)> {
        let bin = codec::encode_compact_seat_input(seat, sequence, tick, axes);
        codec::decode_compact_seat_input(&bin)
    }

    pub fn decode_compact_seat_input_raw(bytes: &[u8]) -> Result<usize> {
        let (_, _, _, axes) = codec::decode_compact_seat_input(bytes)?;
        Ok(axes.len())
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DeltaSimInput {
        pub pos: [i32; 3],
        pub rot: u32,
        pub visible: bool,
        pub components: BTreeMap<String, Value>,
    }

    /// Encode a transition `prev -> cur` via `BinaryEntityDelta::from_quantized` + `encode_delta`
    /// + `decode_delta`, apply the decoded delta onto a client mirror starting at `prev`, and
    /// return the resulting `(pos, rot, visible, components)` on the client.
    pub fn apply_quantized_delta_roundtrip(
        prev: Option<&DeltaSimInput>,
        cur: &DeltaSimInput,
    ) -> Result<DeltaSimInput> {
        let make_ent = |d: &DeltaSimInput| slab::QuantizedEntity {
            net_id: 1,
            id: "e1".into(),
            pos: d.pos,
            rot: d.rot,
            scale: [1000, 1000, 1000],
            visible: d.visible,
            clip: String::new(),
            seconds_ms: 0,
            tint: [255, 255, 255],
            emission: 256,
            opacity: 255,
            parent_net_id: 0,
            parent_id: None,
            components: d.components.clone(),
            state_hash: 0,
            last_changed_tick: 1,
            sleeping: false,
            slab_offset: 0,
            slab_len: 0,
        };
        let cur_ent = make_ent(cur);
        let prev_ent = prev.map(make_ent);
        let delta = codec::BinaryEntityDelta::from_quantized(
            &cur_ent,
            prev_ent.as_ref(),
            Some(&cur.components),
            prev.map(|p| &p.components),
        );
        let mut client = prev.cloned().unwrap_or(DeltaSimInput {
            pos: [0, 0, 0],
            rot: 0,
            visible: true,
            components: BTreeMap::new(),
        });
        let Some(delta) = delta else {
            return Ok(client);
        };
        let frame = codec::BinaryDeltaFrame {
            flags: if prev.is_none() {
                codec::FLAG_BASELINE | codec::FLAG_PROJECTED
            } else {
                codec::FLAG_PROJECTED
            },
            from_tick: 1,
            to_tick: 2,
            server_tick: 2,
            ack: 1,
            next_seq: 1,
            seat: 0,
            generation: 1,
            digest: String::new(),
            names: if prev.is_none() {
                vec![(1, "e1".into())]
            } else {
                vec![]
            },
            entities: vec![delta],
            removed: vec![],
            state_json: None,
            events: vec![],
            clock_json: None,
            commits: vec![],
            ack_seq: None,
            ack_tick: None,
        };
        let bytes = codec::encode_delta(&frame)?;
        let decoded = codec::decode_delta(&bytes)?;
        ensure!(decoded.entities.len() == 1, "expected 1 entity delta");
        let d = &decoded.entities[0];
        if d.field_mask & slab::BIT_POS != 0 {
            if d.field_mask & slab::BIT_POS_DELTA != 0 {
                // Non-wrapping checked add catches encoder wrapping overflow bugs too.
                for i in 0..3 {
                    client.pos[i] = client.pos[i]
                        .checked_add(d.pos[i])
                        .ok_or_else(|| anyhow::anyhow!("BIT_POS_DELTA overflowed i32"))?;
                }
            } else {
                client.pos = d.pos;
            }
        }
        if d.field_mask & slab::BIT_ROT != 0 {
            client.rot = d.rot;
        }
        if d.field_mask & slab::BIT_VIS != 0 {
            client.visible = d.visible;
        }
        if d.field_mask & slab::BIT_COMPONENTS != 0 {
            let raw = d.components_json.as_deref().unwrap_or(b"{}");
            client.components = serde_json::from_slice(raw)?;
        }
        Ok(client)
    }

    pub fn spatial_grid_query_matches_bruteforce(
        positions: &[[f32; 3]],
        cell_size: f32,
        center: [f32; 3],
        radius: f32,
    ) -> (BTreeSet<u32>, BTreeSet<u32>) {
        let mut slab = slab::TickSlab::default();
        for (idx, &p) in positions.iter().enumerate() {
            let net_id = idx as u32 + 1;
            let qpos = slab::quantize_pos(p);
            slab.current.insert(
                net_id,
                slab::QuantizedEntity {
                    net_id,
                    id: format!("e{net_id}"),
                    pos: qpos,
                    rot: 0,
                    scale: [1000, 1000, 1000],
                    visible: true,
                    clip: String::new(),
                    seconds_ms: 0,
                    tint: [255, 255, 255],
                    emission: 256,
                    opacity: 255,
                    parent_net_id: 0,
                    parent_id: None,
                    components: BTreeMap::new(),
                    state_hash: 0,
                    last_changed_tick: 1,
                    sleeping: false,
                    slab_offset: 0,
                    slab_len: 0,
                },
            );
        }
        let grid = relevancy::SpatialGrid::build(&slab, cell_size);
        let got = grid.query_radius(&slab, center, radius);
        let r = radius.max(0.0);
        let r_sq = r * r;
        let mut expected = BTreeSet::new();
        for (&net_id, ent) in &slab.current {
            let p = ent.world_pos();
            let dx = p[0] - center[0];
            let dy = p[1] - center[1];
            let dz = p[2] - center[2];
            if dx * dx + dy * dy + dz * dz <= r_sq {
                expected.insert(net_id);
            }
        }
        (got, expected)
    }
}
mod trace;
mod wire;
mod ws;
use authority::*;
use config::*;
pub use config::MAX_SEATS;
pub use host::{HostReply, HostRequest, HostTransport, run_local_host, serve};
pub use dedicated::run_host_cli;
pub use journal::dispatch;
pub use mesh::cli::{run_mesh_cli, run_proxy_cli};
pub use relay::{RelayConfig, RelayHandle, run_relay_cli, start_relay};

/// Zero-sized Tier-1 compiled authoring plugin descriptor for `pe-network`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NetworkPlugin;

/// Register `NetworkPlugin` globally as an `engine::plugin::AuthorPlugin`.
pub fn register_author() {
    engine::plugin::register_global_author_plugin(NetworkPlugin);
}

/// Register all enabled `pe-network` plugin facets (`AuthorPlugin`).
pub fn register_all() {
    register_author();
}
use peer::*;
use room::*;
use trace::*;
use wire::*;

fn sim<T>(value: world::Result<T>) -> Result<T> {
    value.map_err(anyhow::Error::msg)
}
const PROTOCOL: &str = "engine-local-v1";
