//! Local authoritative multiplayer. Only a build pin and a journal of public
//! inputs survive a process restart. No caller can install a world snapshot.
use crate::{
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

mod authority;
mod codec;
mod config;
mod host;
mod http;
mod journal;
mod lobby;
mod location;
mod pace;
mod package;
mod peer;
mod relay;
mod relay_client;
mod relevancy;
mod rfc6455;
mod room;
pub mod services;
mod slab;
mod datagram;
mod dedicated;
mod standby;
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
pub use relay::{RelayConfig, RelayHandle, run_relay_cli, start_relay};
use peer::*;
use room::*;
use trace::*;
use wire::*;

fn sim<T>(value: world::Result<T>) -> Result<T> {
    value.map_err(anyhow::Error::msg)
}
const PROTOCOL: &str = "engine-local-v1";
