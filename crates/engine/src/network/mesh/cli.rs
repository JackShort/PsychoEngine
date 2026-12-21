//! CLI entrypoints for `pe mesh <coordinator|shard|proxy|soak>` and `pe proxy`.
//!
//! Wires parsed command-line flags to the live mesh servers (`CoordinatorServer`,
//! `ShardServer`, `ProxyServer`) with `PSYCHO_MESH_TOKEN` fallback, native TLS / S2S mTLS,
//! WebTransport UDP datagrams, `--help` usage output, and graceful signal-driven shutdown.

use super::{
    coordinator::RebalancePolicy,
    coordinator_server::{CoordinatorServerConfig, start_coordinator_server},
    protocol::{CellBounds, CellCoord, MeshTopology, ShardAssignment, ShardId},
    proxy_server::{ProxyServerConfig, start_proxy_server},
    shard_server::{ShardServerConfig, start_shard_server},
    tls::{MeshClientTls, MeshS2sTls, MeshServerTls, MeshTlsFiles},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use world::network_view::RelevancyConfig;

const TOKEN_ENV_VAR: &str = "PSYCHO_MESH_TOKEN";
const MAX_TOPOLOGY_FILE_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_SHARD_HEALTH_TICKS: u32 = 15;

const MESH_USAGE: &str = "\
Usage: pe mesh <coordinator|shard|proxy|soak> [OPTIONS]

Subcommands:
  coordinator  Run the authoritative mesh topology coordinator and failover daemon
  shard        Run one live cell-partitioned simulation shard
  proxy        Run an edge replication WebSocket/HTTP/WebTransport proxy (alias: `pe proxy`)
  soak         Run the multi-shard live soak & failover benchmark harness

Run `pe mesh <subcommand> --help` for subcommand options.
Environment:
  PSYCHO_MESH_TOKEN  Shared secret fallback when --token is omitted";

const COORDINATOR_USAGE: &str = "\
Usage: pe mesh coordinator --bind ADDR [--token SECRET] [--db PATH] \
[--cell-size 64] [--topology FILE] [--heartbeat-ms 5000] \
[--split-seats 200] [--merge-seats 40] [--cooldown-ticks 600] \
[--s2s-tls-cert FILE --s2s-tls-key FILE --s2s-tls-ca FILE]";

const SHARD_USAGE: &str = "\
Usage: pe mesh shard --project DIR --shard ID [--bounds MINX,MINY,MINZ:MAXX,MAXY,MAXZ | --standby] \
--bind ADDR [--coordinator ADDR] [--token SECRET] [--cell-size 64] \
[--tick-hz 60] [--health-ticks 15] [--checkpoint-ticks 30] [--hysteresis 2.5] \
[--s2s-tls-cert FILE --s2s-tls-key FILE --s2s-tls-ca FILE [--s2s-tls-server-name NAME]]";

const PROXY_USAGE: &str = "\
Usage: pe mesh proxy --bind ADDR --coordinator ADDR [--token SECRET] \
[--proxy-id ID] [--radius 128] [--byte-budget 4096] [--max-clients 512] \
[--tls-cert FILE --tls-key FILE] \
[--s2s-tls-cert FILE --s2s-tls-key FILE --s2s-tls-ca FILE [--s2s-tls-server-name NAME]] \
[--datagram] [--datagram-bind ADDR] [--datagram-loss PCT]";

#[derive(Clone, Debug, PartialEq)]
struct CoordinatorArgs {
    bind: String,
    token: String,
    db: Option<PathBuf>,
    cell_size: f32,
    cell_size_explicit: bool,
    topology: Option<PathBuf>,
    heartbeat_ms: u64,
    split_seats: usize,
    merge_seats: usize,
    cooldown_ticks: u32,
    s2s_tls: Option<MeshTlsFiles>,
}

#[derive(Clone, Debug, PartialEq)]
struct ShardArgs {
    project: PathBuf,
    shard: ShardId,
    bounds: Option<CellBounds>,
    standby: bool,
    bind: String,
    coordinator: Option<String>,
    token: String,
    cell_size: f32,
    tick_hz: u32,
    health_ticks: u32,
    checkpoint_ticks: u32,
    hysteresis: f32,
    s2s_tls: Option<MeshTlsFiles>,
}

#[derive(Clone, Debug, PartialEq)]
struct ProxyArgs {
    bind: String,
    coordinator: String,
    token: String,
    proxy_id: String,
    radius: f32,
    byte_budget: usize,
    max_clients: usize,
    tls: Option<MeshTlsFiles>,
    s2s_tls: Option<MeshTlsFiles>,
    datagram: bool,
    datagram_bind: Option<String>,
    datagram_loss: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum MeshCommand {
    Coordinator(CoordinatorArgs),
    Shard(ShardArgs),
    Proxy(ProxyArgs),
}

#[derive(Clone, Debug, PartialEq)]
enum MeshCliAction {
    Help(&'static str),
    Run(MeshCommand),
}

/// Parse an inclusive 3D cell bounds string formatted as `MINX,MINY,MINZ:MAXX,MAXY,MAXZ`.
pub fn parse_bounds(spec: &str) -> Result<CellBounds> {
    let trimmed = spec.trim();
    let Some((min_str, max_str)) = trimmed.split_once(':') else {
        bail!("invalid --bounds {spec:?}: expected MINX,MINY,MINZ:MAXX,MAXY,MAXZ");
    };
    ensure!(
        !max_str.contains(':'),
        "invalid --bounds {spec:?}: unexpected extra ':'"
    );
    let min = parse_cell_coord(min_str, "min")?;
    let max = parse_cell_coord(max_str, "max")?;
    let bounds = CellBounds::new(min, max);
    ensure!(
        bounds.valid(),
        "invalid --bounds {spec:?}: min {:?} must be <= max {:?} on every axis",
        bounds.min,
        bounds.max
    );
    Ok(bounds)
}

fn parse_cell_coord(raw: &str, label: &str) -> Result<CellCoord> {
    let parts: Vec<&str> = raw.split(',').collect();
    ensure!(
        parts.len() == 3,
        "invalid {label} cell coordinate {raw:?}: expected x,y,z"
    );
    let mut out = [0i32; 3];
    for (idx, part) in parts.iter().enumerate() {
        out[idx] = part
            .trim()
            .parse::<i32>()
            .with_context(|| format!("invalid integer in {label} cell coordinate {raw:?}"))?;
    }
    Ok(out)
}

/// Convenience entrypoint for `pe proxy [...]` forwarding directly to `pe mesh proxy [...]`.
pub fn run_proxy_cli(args: &[String]) -> Result<()> {
    let mut forwarded = Vec::with_capacity(args.len() + 1);
    forwarded.push("proxy".to_owned());
    forwarded.extend(args.iter().cloned());
    run_mesh_cli(&forwarded)
}

/// CLI entrypoint for `pe mesh <coordinator|shard|proxy|soak> [...]`.
pub fn run_mesh_cli(args: &[String]) -> Result<()> {
    if args.first().map(String::as_str) == Some("soak") {
        return super::soak::run_soak_cli(&args[1..]);
    }
    let env_token = std::env::var(TOKEN_ENV_VAR).ok();
    match parse_mesh_cli(args, env_token.as_deref())? {
        MeshCliAction::Help(usage) => {
            println!("{usage}");
            Ok(())
        }
        MeshCliAction::Run(MeshCommand::Coordinator(opts)) => run_coordinator(opts),
        MeshCliAction::Run(MeshCommand::Shard(opts)) => run_shard(opts),
        MeshCliAction::Run(MeshCommand::Proxy(opts)) => run_proxy(opts),
    }
}

fn resolve_server_tls_files(
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
) -> Result<Option<MeshTlsFiles>> {
    match (cert, key) {
        (None, None) => Ok(None),
        (Some(cert_path), Some(key_path)) => {
            ensure!(
                !cert_path.as_os_str().is_empty() && !key_path.as_os_str().is_empty(),
                "--tls-cert and --tls-key must not be empty"
            );
            Ok(Some(MeshTlsFiles {
                cert_path,
                key_path,
                ca_path: None,
                server_name: None,
            }))
        }
        (Some(_), None) => bail!("--tls-cert requires --tls-key"),
        (None, Some(_)) => bail!("--tls-key requires --tls-cert"),
    }
}

fn resolve_s2s_mtls_files(
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
    ca: Option<PathBuf>,
    server_name: Option<String>,
) -> Result<Option<MeshTlsFiles>> {
    let server_name = server_name.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    });
    match (cert, key, ca) {
        (None, None, None) => {
            ensure!(
                server_name.is_none(),
                "--s2s-tls-server-name requires --s2s-tls-cert, --s2s-tls-key, and --s2s-tls-ca"
            );
            Ok(None)
        }
        (Some(cert_path), Some(key_path), Some(ca_path)) => {
            ensure!(
                !cert_path.as_os_str().is_empty()
                    && !key_path.as_os_str().is_empty()
                    && !ca_path.as_os_str().is_empty(),
                "--s2s-tls-cert, --s2s-tls-key, and --s2s-tls-ca must not be empty"
            );
            Ok(Some(MeshTlsFiles {
                cert_path,
                key_path,
                ca_path: Some(ca_path),
                server_name,
            }))
        }
        _ => bail!(
            "S2S mTLS requires --s2s-tls-cert, --s2s-tls-key, and --s2s-tls-ca together"
        ),
    }
}

fn parse_mesh_cli(args: &[String], env_token: Option<&str>) -> Result<MeshCliAction> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(MeshCliAction::Help(MESH_USAGE));
    };
    match first {
        "-h" | "--help" | "help" => Ok(MeshCliAction::Help(MESH_USAGE)),
        "coordinator" => parse_coordinator_args(&args[1..], env_token),
        "shard" => parse_shard_args(&args[1..], env_token),
        "proxy" => parse_proxy_args(&args[1..], env_token),
        other => bail!("unknown mesh subcommand {other:?}\n{MESH_USAGE}"),
    }
}

fn parse_coordinator_args(args: &[String], env_token: Option<&str>) -> Result<MeshCliAction> {
    let mut bind: Option<String> = None;
    let mut token: Option<String> = None;
    let mut db: Option<PathBuf> = None;
    let mut cell_size: f32 = 64.0;
    let mut cell_size_explicit = false;
    let mut topology: Option<PathBuf> = None;
    let mut heartbeat_ms: u64 = 5000;
    let mut split_seats: usize = 200;
    let mut merge_seats: Option<usize> = None;
    let mut cooldown_ticks: u32 = RebalancePolicy::default().cooldown_ticks;
    let mut s2s_tls_cert: Option<PathBuf> = None;
    let mut s2s_tls_key: Option<PathBuf> = None;
    let mut s2s_tls_ca: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let next = |idx: &mut usize, name: &str| -> Result<String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .with_context(|| format!("missing value for {name}\n{COORDINATOR_USAGE}"))
        };
        match arg {
            "-h" | "--help" => return Ok(MeshCliAction::Help(COORDINATOR_USAGE)),
            "--bind" => bind = Some(next(&mut i, "--bind")?),
            "--token" => token = Some(next(&mut i, "--token")?),
            "--db" => db = Some(PathBuf::from(next(&mut i, "--db")?)),
            "--cell-size" => {
                let raw = next(&mut i, "--cell-size")?;
                cell_size = raw
                    .parse::<f32>()
                    .with_context(|| format!("invalid --cell-size {raw:?}"))?;
                ensure!(
                    cell_size.is_finite() && cell_size > 0.0,
                    "--cell-size must be a finite positive number"
                );
                cell_size_explicit = true;
            }
            "--topology" => topology = Some(PathBuf::from(next(&mut i, "--topology")?)),
            "--heartbeat-ms" => {
                let raw = next(&mut i, "--heartbeat-ms")?;
                heartbeat_ms = raw
                    .parse::<u64>()
                    .with_context(|| format!("invalid --heartbeat-ms {raw:?}"))?;
                ensure!(heartbeat_ms >= 50, "--heartbeat-ms must be at least 50");
            }
            "--split-seats" => {
                let raw = next(&mut i, "--split-seats")?;
                split_seats = raw
                    .parse::<usize>()
                    .with_context(|| format!("invalid --split-seats {raw:?}"))?;
                ensure!(split_seats >= 1, "--split-seats must be at least 1");
            }
            "--merge-seats" => {
                let raw = next(&mut i, "--merge-seats")?;
                let parsed = raw
                    .parse::<usize>()
                    .with_context(|| format!("invalid --merge-seats {raw:?}"))?;
                merge_seats = Some(parsed);
            }
            "--cooldown-ticks" => {
                let raw = next(&mut i, "--cooldown-ticks")?;
                cooldown_ticks = raw
                    .parse::<u32>()
                    .with_context(|| format!("invalid --cooldown-ticks {raw:?}"))?;
            }
            "--s2s-tls-cert" => s2s_tls_cert = Some(PathBuf::from(next(&mut i, "--s2s-tls-cert")?)),
            "--s2s-tls-key" => s2s_tls_key = Some(PathBuf::from(next(&mut i, "--s2s-tls-key")?)),
            "--s2s-tls-ca" => s2s_tls_ca = Some(PathBuf::from(next(&mut i, "--s2s-tls-ca")?)),
            _ => bail!("unknown coordinator option {arg}\n{COORDINATOR_USAGE}"),
        }
        i += 1;
    }

    let bind = bind
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("missing required --bind ADDR\n{COORDINATOR_USAGE}"))?;
    let merge_seats = match merge_seats {
        Some(m) => {
            ensure!(
                m <= split_seats,
                "--merge-seats ({m}) must be <= --split-seats ({split_seats})"
            );
            m
        }
        None => 40.min(split_seats),
    };
    let s2s_tls = resolve_s2s_mtls_files(s2s_tls_cert, s2s_tls_key, s2s_tls_ca, None)?;

    Ok(MeshCliAction::Run(MeshCommand::Coordinator(
        CoordinatorArgs {
            bind,
            token: resolve_token(token, env_token),
            db,
            cell_size,
            cell_size_explicit,
            topology,
            heartbeat_ms,
            split_seats,
            merge_seats,
            cooldown_ticks,
            s2s_tls,
        },
    )))
}

fn parse_shard_args(args: &[String], env_token: Option<&str>) -> Result<MeshCliAction> {
    let mut project: Option<PathBuf> = None;
    let mut shard: Option<ShardId> = None;
    let mut bounds: Option<CellBounds> = None;
    let mut standby = false;
    let mut bind: Option<String> = None;
    let mut coordinator: Option<String> = None;
    let mut token: Option<String> = None;
    let mut cell_size: f32 = 64.0;
    let mut tick_hz: u32 = 60;
    let mut health_ticks: u32 = DEFAULT_SHARD_HEALTH_TICKS;
    let mut checkpoint_ticks: u32 = 30;
    let mut hysteresis: f32 = 2.5;
    let mut s2s_tls_cert: Option<PathBuf> = None;
    let mut s2s_tls_key: Option<PathBuf> = None;
    let mut s2s_tls_ca: Option<PathBuf> = None;
    let mut s2s_tls_server_name: Option<String> = None;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let next = |idx: &mut usize, name: &str| -> Result<String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .with_context(|| format!("missing value for {name}\n{SHARD_USAGE}"))
        };
        match arg {
            "-h" | "--help" => return Ok(MeshCliAction::Help(SHARD_USAGE)),
            "--project" => project = Some(PathBuf::from(next(&mut i, "--project")?)),
            "--shard" => {
                let raw = next(&mut i, "--shard")?;
                let id = raw
                    .parse::<u16>()
                    .with_context(|| format!("invalid --shard {raw:?}: expected 0..=65535"))?;
                shard = Some(ShardId(id));
            }
            "--bounds" => {
                let raw = next(&mut i, "--bounds")?;
                bounds = Some(parse_bounds(&raw)?);
            }
            "--standby" => standby = true,
            "--bind" => bind = Some(next(&mut i, "--bind")?),
            "--coordinator" => coordinator = Some(next(&mut i, "--coordinator")?),
            "--token" => token = Some(next(&mut i, "--token")?),
            "--cell-size" => {
                let raw = next(&mut i, "--cell-size")?;
                cell_size = raw
                    .parse::<f32>()
                    .with_context(|| format!("invalid --cell-size {raw:?}"))?;
                ensure!(
                    cell_size.is_finite() && cell_size > 0.0,
                    "--cell-size must be a finite positive number"
                );
            }
            "--tick-hz" => {
                let raw = next(&mut i, "--tick-hz")?;
                tick_hz = raw
                    .parse::<u32>()
                    .with_context(|| format!("invalid --tick-hz {raw:?}"))?;
                ensure!(
                    (1..=240).contains(&tick_hz),
                    "--tick-hz must be between 1 and 240"
                );
            }
            "--health-ticks" => {
                let raw = next(&mut i, "--health-ticks")?;
                health_ticks = raw
                    .parse::<u32>()
                    .with_context(|| format!("invalid --health-ticks {raw:?}"))?;
                ensure!(health_ticks >= 1, "--health-ticks must be at least 1");
            }
            "--checkpoint-ticks" => {
                let raw = next(&mut i, "--checkpoint-ticks")?;
                checkpoint_ticks = raw
                    .parse::<u32>()
                    .with_context(|| format!("invalid --checkpoint-ticks {raw:?}"))?;
                ensure!(
                    checkpoint_ticks >= 1,
                    "--checkpoint-ticks must be at least 1"
                );
            }
            "--hysteresis" => {
                let raw = next(&mut i, "--hysteresis")?;
                hysteresis = raw
                    .parse::<f32>()
                    .with_context(|| format!("invalid --hysteresis {raw:?}"))?;
                ensure!(
                    hysteresis.is_finite() && hysteresis >= 0.0,
                    "--hysteresis must be a finite non-negative number"
                );
            }
            "--s2s-tls-cert" => s2s_tls_cert = Some(PathBuf::from(next(&mut i, "--s2s-tls-cert")?)),
            "--s2s-tls-key" => s2s_tls_key = Some(PathBuf::from(next(&mut i, "--s2s-tls-key")?)),
            "--s2s-tls-ca" => s2s_tls_ca = Some(PathBuf::from(next(&mut i, "--s2s-tls-ca")?)),
            "--s2s-tls-server-name" => {
                s2s_tls_server_name = Some(next(&mut i, "--s2s-tls-server-name")?)
            }
            _ => bail!("unknown shard option {arg}\n{SHARD_USAGE}"),
        }
        i += 1;
    }

    let project = project
        .filter(|p| !p.as_os_str().is_empty())
        .with_context(|| format!("missing required --project DIR\n{SHARD_USAGE}"))?;
    let shard = shard.with_context(|| format!("missing required --shard ID\n{SHARD_USAGE}"))?;
    ensure!(
        !(standby && bounds.is_some()),
        "--standby cannot be combined with --bounds"
    );
    if !standby && bounds.is_none() {
        bail!("missing required --bounds MINX,MINY,MINZ:MAXX,MAXY,MAXZ (or --standby)\n{SHARD_USAGE}");
    }
    let bind = bind
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("missing required --bind ADDR\n{SHARD_USAGE}"))?;
    let s2s_tls = resolve_s2s_mtls_files(
        s2s_tls_cert,
        s2s_tls_key,
        s2s_tls_ca,
        s2s_tls_server_name,
    )?;

    Ok(MeshCliAction::Run(MeshCommand::Shard(ShardArgs {
        project,
        shard,
        bounds,
        standby,
        bind,
        coordinator: coordinator.filter(|s| !s.trim().is_empty()),
        token: resolve_token(token, env_token),
        cell_size,
        tick_hz,
        health_ticks,
        checkpoint_ticks,
        hysteresis,
        s2s_tls,
    })))
}

fn parse_proxy_args(args: &[String], env_token: Option<&str>) -> Result<MeshCliAction> {
    let mut bind: Option<String> = None;
    let mut coordinator: Option<String> = None;
    let mut token: Option<String> = None;
    let mut proxy_id = "proxy-0".to_owned();
    let mut radius: f32 = 128.0;
    let mut byte_budget: usize = 4096;
    let mut max_clients: usize = 512;
    let mut tls_cert: Option<PathBuf> = None;
    let mut tls_key: Option<PathBuf> = None;
    let mut s2s_tls_cert: Option<PathBuf> = None;
    let mut s2s_tls_key: Option<PathBuf> = None;
    let mut s2s_tls_ca: Option<PathBuf> = None;
    let mut s2s_tls_server_name: Option<String> = None;
    let mut datagram = false;
    let mut datagram_bind: Option<String> = None;
    let mut datagram_loss: u32 = 0;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let next = |idx: &mut usize, name: &str| -> Result<String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .with_context(|| format!("missing value for {name}\n{PROXY_USAGE}"))
        };
        match arg {
            "-h" | "--help" => return Ok(MeshCliAction::Help(PROXY_USAGE)),
            "--bind" => bind = Some(next(&mut i, "--bind")?),
            "--coordinator" => coordinator = Some(next(&mut i, "--coordinator")?),
            "--token" => token = Some(next(&mut i, "--token")?),
            "--proxy-id" => {
                proxy_id = next(&mut i, "--proxy-id")?;
                ensure!(!proxy_id.trim().is_empty(), "--proxy-id must not be empty");
            }
            "--radius" => {
                let raw = next(&mut i, "--radius")?;
                radius = raw
                    .parse::<f32>()
                    .with_context(|| format!("invalid --radius {raw:?}"))?;
                ensure!(
                    radius.is_finite() && (1.0..=100_000.0).contains(&radius),
                    "--radius must be between 1 and 100000 metres"
                );
            }
            "--byte-budget" => {
                let raw = next(&mut i, "--byte-budget")?;
                byte_budget = raw
                    .parse::<usize>()
                    .with_context(|| format!("invalid --byte-budget {raw:?}"))?;
                ensure!(
                    (64..=65_536).contains(&byte_budget),
                    "--byte-budget must be between 64 and 65536 bytes"
                );
            }
            "--max-clients" => {
                let raw = next(&mut i, "--max-clients")?;
                max_clients = raw
                    .parse::<usize>()
                    .with_context(|| format!("invalid --max-clients {raw:?}"))?;
                ensure!(max_clients >= 1, "--max-clients must be at least 1");
            }
            "--tls-cert" => tls_cert = Some(PathBuf::from(next(&mut i, "--tls-cert")?)),
            "--tls-key" => tls_key = Some(PathBuf::from(next(&mut i, "--tls-key")?)),
            "--s2s-tls-cert" => s2s_tls_cert = Some(PathBuf::from(next(&mut i, "--s2s-tls-cert")?)),
            "--s2s-tls-key" => s2s_tls_key = Some(PathBuf::from(next(&mut i, "--s2s-tls-key")?)),
            "--s2s-tls-ca" => s2s_tls_ca = Some(PathBuf::from(next(&mut i, "--s2s-tls-ca")?)),
            "--s2s-tls-server-name" => {
                s2s_tls_server_name = Some(next(&mut i, "--s2s-tls-server-name")?)
            }
            "--datagram" => datagram = true,
            "--datagram-bind" => {
                let addr = next(&mut i, "--datagram-bind")?;
                ensure!(
                    !addr.trim().is_empty(),
                    "--datagram-bind must not be empty"
                );
                datagram_bind = Some(addr);
            }
            "--datagram-loss" => {
                let raw = next(&mut i, "--datagram-loss")?;
                datagram_loss = raw
                    .parse::<u32>()
                    .with_context(|| format!("invalid --datagram-loss {raw:?}"))?;
                ensure!(
                    datagram_loss <= 100,
                    "--datagram-loss must be between 0 and 100"
                );
            }
            _ => bail!("unknown proxy option {arg}\n{PROXY_USAGE}"),
        }
        i += 1;
    }

    let bind = bind
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("missing required --bind ADDR\n{PROXY_USAGE}"))?;
    let coordinator = coordinator
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("missing required --coordinator ADDR\n{PROXY_USAGE}"))?;
    let tls = resolve_server_tls_files(tls_cert, tls_key)?;
    let s2s_tls = resolve_s2s_mtls_files(
        s2s_tls_cert,
        s2s_tls_key,
        s2s_tls_ca,
        s2s_tls_server_name,
    )?;

    Ok(MeshCliAction::Run(MeshCommand::Proxy(ProxyArgs {
        bind,
        coordinator,
        token: resolve_token(token, env_token),
        proxy_id,
        radius,
        byte_budget,
        max_clients,
        tls,
        s2s_tls,
        datagram,
        datagram_bind,
        datagram_loss,
    })))
}

fn resolve_token(cli_token: Option<String>, env_token: Option<&str>) -> String {
    if let Some(tok) = cli_token {
        return tok;
    }
    env_token.unwrap_or_default().to_owned()
}

fn load_topology_file(path: &Path) -> Result<MeshTopology> {
    let bytes = fs::read(path).with_context(|| format!("read topology file {}", path.display()))?;
    ensure!(
        bytes.len() <= MAX_TOPOLOGY_FILE_BYTES,
        "topology file {} exceeds {MAX_TOPOLOGY_FILE_BYTES} bytes",
        path.display()
    );
    serde_json::from_slice(&bytes)
        .with_context(|| format!("parse topology JSON {}", path.display()))
}

fn run_coordinator(opts: CoordinatorArgs) -> Result<()> {
    let mut initial_topology = match &opts.topology {
        Some(path) => load_topology_file(path)?,
        None => MeshTopology {
            version: 0,
            cell_size: opts.cell_size,
            shards: BTreeMap::new(),
        },
    };
    if opts.cell_size_explicit
        || !initial_topology.cell_size.is_finite()
        || initial_topology.cell_size <= 0.0
    {
        initial_topology.cell_size = opts.cell_size;
    }

    let rebalance_policy = RebalancePolicy {
        split_seats: opts.split_seats,
        merge_seats: opts.merge_seats,
        cooldown_ticks: opts.cooldown_ticks,
        ..RebalancePolicy::default()
    };

    let s2s_tls = match &opts.s2s_tls {
        Some(files) => Some(MeshServerTls::from_pem_files(files, true)?),
        None => None,
    };
    let s2s_tls_enabled = s2s_tls.is_some();

    let config = CoordinatorServerConfig {
        bind_addr: opts.bind,
        token: opts.token,
        db_path: opts.db,
        initial_topology,
        rebalance_policy,
        heartbeat_timeout: Duration::from_millis(opts.heartbeat_ms),
        s2s_tls,
        ..CoordinatorServerConfig::default()
    };

    let handle = start_coordinator_server(config)?;
    println!(
        "{}",
        json!({
            "ready": true,
            "role": "coordinator",
            "bind": handle.addr().to_string(),
            "topologyVersion": handle.topology().version,
            "s2sTls": s2s_tls_enabled,
        })
    );
    io::stdout().flush()?;

    let stop = install_shutdown_flag();
    wait_for_shutdown(&stop);
    handle.shutdown();
    Ok(())
}

fn run_shard(opts: ShardArgs) -> Result<()> {
    let project = crate::project::read(&opts.project)
        .with_context(|| format!("load project at {}", opts.project.display()))?;
    let code = crate::project::compile(&project)
        .with_context(|| format!("compile project rules at {}", opts.project.display()))?;

    let initial_topology = if opts.standby {
        MeshTopology {
            version: 0,
            cell_size: opts.cell_size,
            shards: BTreeMap::new(),
        }
    } else {
        let bounds = opts
            .bounds
            .context("non-standby shard requires cell bounds")?;
        let mut shards = BTreeMap::new();
        shards.insert(
            opts.shard,
            ShardAssignment {
                shard: opts.shard,
                bounds,
                address: opts.bind.clone(),
                epoch: 1,
            },
        );
        MeshTopology {
            version: 1,
            cell_size: opts.cell_size,
            shards,
        }
    };

    let s2s_tls = match &opts.s2s_tls {
        Some(files) => Some(MeshS2sTls::from_mtls_files(files)?),
        None => None,
    };
    let s2s_tls_enabled = s2s_tls.is_some();

    let seed = project.game.seed;
    let mut config =
        ShardServerConfig::new(opts.shard, opts.bind, opts.token, initial_topology, project);
    config.coordinator_addr = opts.coordinator;
    config.compiled_rules = Some(code);
    config.seed = seed;
    config.tick_interval = Duration::from_secs_f64(1.0 / f64::from(opts.tick_hz));
    config.health_interval_ticks = opts.health_ticks;
    config.checkpoint_interval_ticks = opts.checkpoint_ticks;
    config.hysteresis_m = opts.hysteresis;
    config.s2s_tls = s2s_tls;

    let handle = start_shard_server(config)?;
    println!(
        "{}",
        json!({
            "ready": true,
            "role": "shard",
            "shard": opts.shard.0,
            "standby": opts.standby,
            "bind": handle.addr().to_string(),
            "s2sTls": s2s_tls_enabled,
        })
    );
    io::stdout().flush()?;

    let stop = install_shutdown_flag();
    wait_for_shutdown(&stop);
    handle.shutdown();
    Ok(())
}

fn run_proxy(opts: ProxyArgs) -> Result<()> {
    let tls = match &opts.tls {
        Some(files) => Some(MeshServerTls::from_pem_files(files, false)?),
        None => None,
    };
    let s2s_tls = match &opts.s2s_tls {
        Some(files) => Some(MeshClientTls::from_pem_files(files)?),
        None => None,
    };
    let tls_enabled = tls.is_some();
    let s2s_tls_enabled = s2s_tls.is_some();

    let config = ProxyServerConfig {
        proxy_id: opts.proxy_id.clone(),
        bind_addr: opts.bind,
        coordinator_addr: Some(opts.coordinator),
        token: opts.token,
        initial_topology: MeshTopology::default(),
        relevancy: RelevancyConfig {
            radius: opts.radius,
            byte_budget: opts.byte_budget,
            ..RelevancyConfig::default()
        },
        max_clients: opts.max_clients,
        tls,
        s2s_tls,
        datagram: opts.datagram,
        datagram_bind: opts.datagram_bind,
        datagram_loss: opts.datagram_loss,
        ..ProxyServerConfig::default()
    };

    let handle = start_proxy_server(config)?;
    let (datagram_port, datagram_certificate) = match handle.datagram_info() {
        Some((port, cert)) => (Some(port), Some(cert)),
        None => (None, None),
    };
    println!(
        "{}",
        json!({
            "ready": true,
            "role": "proxy",
            "proxyId": opts.proxy_id,
            "bind": handle.ws_addr().to_string(),
            "tls": tls_enabled,
            "s2sTls": s2s_tls_enabled,
            "datagramPort": datagram_port,
            "datagramCertificate": datagram_certificate,
        })
    );
    io::stdout().flush()?;

    let stop = install_shutdown_flag();
    wait_for_shutdown(&stop);
    handle.shutdown();
    Ok(())
}

fn install_shutdown_flag() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let _ = std::thread::Builder::new()
        .name("mesh-signals".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async {
                #[cfg(unix)]
                {
                    use std::task::Poll;
                    use tokio::signal::unix::{SignalKind, signal};
                    let Ok(mut term) = signal(SignalKind::terminate()) else {
                        return;
                    };
                    let Ok(mut intr) = signal(SignalKind::interrupt()) else {
                        return;
                    };
                    std::future::poll_fn(|cx| {
                        let a = term.poll_recv(cx).is_ready();
                        let b = intr.poll_recv(cx).is_ready();
                        if a || b {
                            Poll::Ready(())
                        } else {
                            Poll::Pending
                        }
                    })
                    .await;
                }
                #[cfg(not(unix))]
                {
                    let _ = tokio::signal::ctrl_c().await;
                }
                flag.store(true, Ordering::SeqCst);
            });
        });
    stop
}

fn wait_for_shutdown(stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn parse_bounds_handles_valid_negative_and_invalid_specs() {
        assert_eq!(
            parse_bounds("0,0,0:3,0,3").unwrap(),
            CellBounds::new([0, 0, 0], [3, 0, 3])
        );
        assert_eq!(
            parse_bounds(" -4, -1, -2 : 0, 2, 5 ").unwrap(),
            CellBounds::new([-4, -1, -2], [0, 2, 5])
        );
        // Missing colon, extra colon, bad arity, non-integer, and inverted axes must fail.
        assert!(parse_bounds("0,0,0").is_err());
        assert!(parse_bounds("0,0,0:1,1,1:2,2,2").is_err());
        assert!(parse_bounds("0,0:1,1,1").is_err());
        assert!(parse_bounds("0,x,0:1,1,1").is_err());
        assert!(parse_bounds("5,0,0:3,0,3").is_err());
        assert!(parse_bounds("0,2,0:1,1,1").is_err());
    }

    #[test]
    fn parses_coordinator_flags_defaults_and_env_token_fallback() {
        let parsed = parse_mesh_cli(
            &s(&["coordinator", "--bind", "127.0.0.1:7000"]),
            Some("env-secret"),
        )
        .unwrap();
        assert_eq!(
            parsed,
            MeshCliAction::Run(MeshCommand::Coordinator(CoordinatorArgs {
                bind: "127.0.0.1:7000".into(),
                token: "env-secret".into(),
                db: None,
                cell_size: 64.0,
                cell_size_explicit: false,
                topology: None,
                heartbeat_ms: 5000,
                split_seats: 200,
                merge_seats: 40,
                cooldown_ticks: 600,
                s2s_tls: None,
            }))
        );

        let full = parse_mesh_cli(
            &s(&[
                "coordinator",
                "--bind",
                "0.0.0.0:7000",
                "--token",
                "cli-secret",
                "--db",
                "/tmp/mesh.sqlite",
                "--cell-size",
                "32",
                "--topology",
                "topo.json",
                "--heartbeat-ms",
                "2500",
                "--split-seats",
                "120",
                "--merge-seats",
                "25",
                "--cooldown-ticks",
                "90",
                "--s2s-tls-cert",
                "/etc/mesh/coord.crt",
                "--s2s-tls-key",
                "/etc/mesh/coord.key",
                "--s2s-tls-ca",
                "/etc/mesh/ca.crt",
            ]),
            Some("env-secret"),
        )
        .unwrap();
        assert_eq!(
            full,
            MeshCliAction::Run(MeshCommand::Coordinator(CoordinatorArgs {
                bind: "0.0.0.0:7000".into(),
                token: "cli-secret".into(),
                db: Some(PathBuf::from("/tmp/mesh.sqlite")),
                cell_size: 32.0,
                cell_size_explicit: true,
                topology: Some(PathBuf::from("topo.json")),
                heartbeat_ms: 2500,
                split_seats: 120,
                merge_seats: 25,
                cooldown_ticks: 90,
                s2s_tls: Some(MeshTlsFiles {
                    cert_path: PathBuf::from("/etc/mesh/coord.crt"),
                    key_path: PathBuf::from("/etc/mesh/coord.key"),
                    ca_path: Some(PathBuf::from("/etc/mesh/ca.crt")),
                    server_name: None,
                }),
            }))
        );
    }

    #[test]
    fn parses_shard_flags_defaults_and_overrides() {
        let parsed = parse_mesh_cli(
            &s(&[
                "shard",
                "--project",
                "/work/mmo",
                "--shard",
                "2",
                "--bounds",
                "-4,0,-4:3,0,3",
                "--bind",
                "127.0.0.1:7102",
                "--coordinator",
                "127.0.0.1:7000",
                "--cell-size",
                "32",
                "--tick-hz",
                "30",
                "--health-ticks",
                "10",
                "--checkpoint-ticks",
                "15",
                "--hysteresis",
                "3.5",
                "--s2s-tls-cert",
                "/etc/mesh/s2.crt",
                "--s2s-tls-key",
                "/etc/mesh/s2.key",
                "--s2s-tls-ca",
                "/etc/mesh/ca.crt",
                "--s2s-tls-server-name",
                "mesh.internal",
            ]),
            Some("tok-from-env"),
        )
        .unwrap();
        assert_eq!(
            parsed,
            MeshCliAction::Run(MeshCommand::Shard(ShardArgs {
                project: PathBuf::from("/work/mmo"),
                shard: ShardId(2),
                bounds: Some(CellBounds::new([-4, 0, -4], [3, 0, 3])),
                standby: false,
                bind: "127.0.0.1:7102".into(),
                coordinator: Some("127.0.0.1:7000".into()),
                token: "tok-from-env".into(),
                cell_size: 32.0,
                tick_hz: 30,
                health_ticks: 10,
                checkpoint_ticks: 15,
                hysteresis: 3.5,
                s2s_tls: Some(MeshTlsFiles {
                    cert_path: PathBuf::from("/etc/mesh/s2.crt"),
                    key_path: PathBuf::from("/etc/mesh/s2.key"),
                    ca_path: Some(PathBuf::from("/etc/mesh/ca.crt")),
                    server_name: Some("mesh.internal".into()),
                }),
            }))
        );

        let standby = parse_mesh_cli(
            &s(&[
                "shard",
                "--project",
                "/work/mmo",
                "--shard",
                "3",
                "--standby",
                "--bind",
                "127.0.0.1:7103",
                "--coordinator",
                "127.0.0.1:7000",
            ]),
            None,
        )
        .unwrap();
        assert_eq!(
            standby,
            MeshCliAction::Run(MeshCommand::Shard(ShardArgs {
                project: PathBuf::from("/work/mmo"),
                shard: ShardId(3),
                bounds: None,
                standby: true,
                bind: "127.0.0.1:7103".into(),
                coordinator: Some("127.0.0.1:7000".into()),
                token: String::new(),
                cell_size: 64.0,
                tick_hz: 60,
                health_ticks: 15,
                checkpoint_ticks: 30,
                hysteresis: 2.5,
                s2s_tls: None,
            }))
        );
    }

    #[test]
    fn parses_proxy_flags_defaults_and_overrides() {
        let defaults = parse_mesh_cli(
            &s(&[
                "proxy",
                "--bind",
                "0.0.0.0:7777",
                "--coordinator",
                "127.0.0.1:7000",
            ]),
            Some("proxy-env-tok"),
        )
        .unwrap();
        assert_eq!(
            defaults,
            MeshCliAction::Run(MeshCommand::Proxy(ProxyArgs {
                bind: "0.0.0.0:7777".into(),
                coordinator: "127.0.0.1:7000".into(),
                token: "proxy-env-tok".into(),
                proxy_id: "proxy-0".into(),
                radius: 128.0,
                byte_budget: 4096,
                max_clients: 512,
                tls: None,
                s2s_tls: None,
                datagram: false,
                datagram_bind: None,
                datagram_loss: 0,
            }))
        );

        let full = parse_mesh_cli(
            &s(&[
                "proxy",
                "--bind",
                "127.0.0.1:8080",
                "--coordinator",
                "10.0.0.5:7000",
                "--token",
                "explicit",
                "--proxy-id",
                "edge-us-east-1",
                "--radius",
                "256",
                "--byte-budget",
                "8192",
                "--max-clients",
                "1024",
                "--tls-cert",
                "/etc/edge/fullchain.pem",
                "--tls-key",
                "/etc/edge/privkey.pem",
                "--s2s-tls-cert",
                "/etc/mesh/proxy.crt",
                "--s2s-tls-key",
                "/etc/mesh/proxy.key",
                "--s2s-tls-ca",
                "/etc/mesh/ca.crt",
                "--s2s-tls-server-name",
                "mesh.internal",
                "--datagram",
                "--datagram-bind",
                "127.0.0.1:8443",
                "--datagram-loss",
                "12",
            ]),
            None,
        )
        .unwrap();
        assert_eq!(
            full,
            MeshCliAction::Run(MeshCommand::Proxy(ProxyArgs {
                bind: "127.0.0.1:8080".into(),
                coordinator: "10.0.0.5:7000".into(),
                token: "explicit".into(),
                proxy_id: "edge-us-east-1".into(),
                radius: 256.0,
                byte_budget: 8192,
                max_clients: 1024,
                tls: Some(MeshTlsFiles {
                    cert_path: PathBuf::from("/etc/edge/fullchain.pem"),
                    key_path: PathBuf::from("/etc/edge/privkey.pem"),
                    ca_path: None,
                    server_name: None,
                }),
                s2s_tls: Some(MeshTlsFiles {
                    cert_path: PathBuf::from("/etc/mesh/proxy.crt"),
                    key_path: PathBuf::from("/etc/mesh/proxy.key"),
                    ca_path: Some(PathBuf::from("/etc/mesh/ca.crt")),
                    server_name: Some("mesh.internal".into()),
                }),
                datagram: true,
                datagram_bind: Some("127.0.0.1:8443".into()),
                datagram_loss: 12,
            }))
        );
    }

    #[test]
    fn validates_tls_mtls_standby_and_datagram_flag_pairs() {
        // Proxy --tls-cert / --tls-key must be paired.
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--tls-cert",
                    "server.crt"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--tls-key",
                    "server.key"
                ]),
                None
            )
            .is_err()
        );

        // S2S mTLS flags require cert + key + ca together on coordinator, shard, and proxy.
        assert!(
            parse_mesh_cli(
                &s(&[
                    "coordinator",
                    "--bind",
                    "127.0.0.1:7000",
                    "--s2s-tls-cert",
                    "c.crt",
                    "--s2s-tls-key",
                    "c.key"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "shard",
                    "--project",
                    "/p",
                    "--shard",
                    "0",
                    "--standby",
                    "--bind",
                    "127.0.0.1:7001",
                    "--s2s-tls-cert",
                    "s.crt"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--s2s-tls-cert",
                    "p.crt",
                    "--s2s-tls-key",
                    "p.key"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--s2s-tls-server-name",
                    "mesh.local"
                ]),
                None
            )
            .is_err()
        );

        // Standby cannot be combined with --bounds, and non-standby requires --bounds.
        assert!(
            parse_mesh_cli(
                &s(&[
                    "shard",
                    "--project",
                    "/p",
                    "--shard",
                    "1",
                    "--standby",
                    "--bounds",
                    "0,0,0:1,0,1",
                    "--bind",
                    "127.0.0.1:7001"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "shard",
                    "--project",
                    "/p",
                    "--shard",
                    "1",
                    "--standby",
                    "--bind",
                    "127.0.0.1:7001",
                    "--health-ticks",
                    "0"
                ]),
                None
            )
            .is_err()
        );

        // Datagram loss out of range and empty --datagram-bind are rejected.
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--datagram",
                    "--datagram-loss",
                    "101"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--datagram-bind",
                    "   "
                ]),
                None
            )
            .is_err()
        );

        // Usage text documents `soak`.
        assert!(MESH_USAGE.contains("soak"));
    }

    #[test]
    fn handles_help_and_rejects_invalid_or_missing_flags() {
        assert_eq!(
            parse_mesh_cli(&s(&[]), None).unwrap(),
            MeshCliAction::Help(MESH_USAGE)
        );
        assert_eq!(
            parse_mesh_cli(&s(&["--help"]), None).unwrap(),
            MeshCliAction::Help(MESH_USAGE)
        );
        assert_eq!(
            parse_mesh_cli(&s(&["-h"]), None).unwrap(),
            MeshCliAction::Help(MESH_USAGE)
        );
        assert_eq!(
            parse_mesh_cli(&s(&["coordinator", "--help"]), None).unwrap(),
            MeshCliAction::Help(COORDINATOR_USAGE)
        );
        assert_eq!(
            parse_mesh_cli(&s(&["shard", "-h"]), None).unwrap(),
            MeshCliAction::Help(SHARD_USAGE)
        );
        assert_eq!(
            parse_mesh_cli(&s(&["proxy", "--help"]), None).unwrap(),
            MeshCliAction::Help(PROXY_USAGE)
        );
        assert!(run_mesh_cli(&s(&["--help"])).is_ok());
        assert!(run_proxy_cli(&s(&["--help"])).is_ok());

        // Unknown subcommand & unknown flags.
        assert!(parse_mesh_cli(&s(&["unknown"]), None).is_err());
        assert!(
            parse_mesh_cli(
                &s(&["coordinator", "--bind", "127.0.0.1:7000", "--bogus"]),
                None
            )
            .is_err()
        );
        assert!(parse_mesh_cli(&s(&["shard", "--bogus"]), None).is_err());
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--bogus"
                ]),
                None
            )
            .is_err()
        );

        // Missing required flags.
        assert!(parse_mesh_cli(&s(&["coordinator"]), None).is_err());
        assert!(
            parse_mesh_cli(&s(&["shard", "--project", "/tmp/p", "--shard", "0"]), None).is_err()
        );
        assert!(parse_mesh_cli(&s(&["proxy", "--bind", "127.0.0.1:7777"]), None).is_err());

        // Invalid values.
        assert!(
            parse_mesh_cli(
                &s(&[
                    "coordinator",
                    "--bind",
                    "127.0.0.1:7000",
                    "--split-seats",
                    "10",
                    "--merge-seats",
                    "20"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "shard",
                    "--project",
                    "/p",
                    "--shard",
                    "0",
                    "--bounds",
                    "0,0,0:1,0,1",
                    "--bind",
                    "127.0.0.1:7001",
                    "--tick-hz",
                    "0"
                ]),
                None
            )
            .is_err()
        );
        assert!(
            parse_mesh_cli(
                &s(&[
                    "proxy",
                    "--bind",
                    "127.0.0.1:7777",
                    "--coordinator",
                    "127.0.0.1:7000",
                    "--byte-budget",
                    "16"
                ]),
                None
            )
            .is_err()
        );
    }
}
