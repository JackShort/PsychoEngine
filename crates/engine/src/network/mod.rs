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
mod rfc6455;
mod room;
pub mod services;
mod datagram;
mod dedicated;
mod standby;
mod tcp;
#[cfg(test)]
mod testing;
mod trace;
mod wire;
mod ws;
use authority::*;
use config::*;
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
