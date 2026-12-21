# Layer 2 Multi-Server World Meshing

PsychoEngine's networking is stacked in two compatible layers:

1. **Layer 1 — Iris-style Server-Projected Replication ([network.md](network.md), [network-rooms.md](network-rooms.md)):**
   Single-shard rooms scale up to **254 seats** (`0..=253`, below `PLAYER_NONE = 255`), **2,048 active axes/tick**, **320 WebSocket peers / 512 connections**, quantize-once `TickSlab`, multi-threaded `relevancy::project_seats_parallel` wired directly into `Room::sync_projected_batch` and the live `host.rs` tick loop (bit-for-bit identical to sequential projection), `0xB1` binary deltas, and WebTransport UDP datagrams. Single-player exports and v1 lockstep recordings remain 100% standalone and unchanged.
2. **Layer 2 — Multi-Server World Meshing (`crates/engine/src/network/mesh/`):**
   Splits one continuous 3D cell-streamed world (`cells.stream`) across multiple cooperating shard authorities behind an Edge Replication Proxy (`pe proxy` / `pe mesh proxy`) and a SQLite-backed Coordinator (`pe mesh coordinator`), so browser clients keep one persistent WebSocket/WebTransport connection with zero loading screens or entity pops across server boundaries.

```text
  Browser Clients (1 persistent WS / WebTransport connection — zero reconnects)
         │                                       │
         ▼                                       ▼
  ┌──────────────────────────────────────────────────────┐
  │  ProxyServer (`pe proxy` / `mesh/proxy_server.rs`)   │
  │  • RFC 6455 WS/WSS + HTTP/HTTPS /health & /status    │
  │  • WebTransport UDP datagrams (`0xB1`/`0xB2` fast)   │
  │  • Bijective GlobalNetId <-> u32 wire ID table       │
  │  • Epoch-fenced multi-shard SlabFrame merge          │
  │  • Unified visibility, hierarchy, budget & 0xB1 out  │
  │  • Transparent seat input routing across migrations  │
  └───────────────┬──────────────────────┬───────────────┘
                  │ SlabFrames & Inputs  │ (optional mTLS)
         ┌────────▼────────┐    ┌────────▼────────┐
         │ Shard A         │◄──►│ Shard B         │  ◄── Framed TCP / mTLS S2S (`mesh/transport.rs`)
         │ `pe mesh shard` │    │ `pe mesh shard` │      1-cell kinematic border ghosts, atomic
         └────────┬────────┘    └────────┬────────┘      handoff, CrossShardIntents, split drains
                  └──────────┬───────────┘
                             ▼
     CoordinatorServer (`pe mesh coordinator`) + SQLite MeshStore
     (topology ownership, hot-cell split/merge, heartbeat crash failover)
```

## CLI Entrypoints

Set `PSYCHO_MESH_TOKEN` (or pass `--token SECRET`) to authenticate all S2S links with constant-time `Hello`/`Welcome` verification.

```sh
# 1. Start the topology coordinator & SQLite failover daemon (add --s2s-tls-* for mTLS)
pe mesh coordinator --bind 127.0.0.1:7000 --token "$PSYCHO_MESH_TOKEN" --db mesh.sqlite --cell-size 64 \
  [--s2s-tls-cert coord.crt --s2s-tls-key coord.key --s2s-tls-ca ca.crt]

# 2. Start adjacent cell-partitioned shards + an optional hot-standby shard
pe mesh shard --project ./my-game --shard 0 --bounds -1,0,-1:-1,0,1 --bind 127.0.0.1:7100 --coordinator 127.0.0.1:7000
pe mesh shard --project ./my-game --shard 1 --bounds  0,0,-1:0,0,1  --bind 127.0.0.1:7101 --coordinator 127.0.0.1:7000
pe mesh shard --project ./my-game --shard 2 --standby               --bind 127.0.0.1:7102 --coordinator 127.0.0.1:7000

# 3. Start the Edge Replication Proxy with native WSS TLS, S2S mTLS, and WebTransport UDP datagrams
pe proxy --bind 0.0.0.0:7777 --coordinator 127.0.0.1:7000 --radius 128 --byte-budget 4096 \
  [--tls-cert edge.crt --tls-key edge.key] \
  [--s2s-tls-cert proxy.crt --s2s-tls-key proxy.key --s2s-tls-ca ca.crt] \
  [--datagram --datagram-bind 0.0.0.0:7777]

# 4. Run the multi-process 200+ seat soak benchmark (real OS processes + hot-split + crash failover)
pe mesh soak --seats 204 --duration-seconds 5 --tick-hz 60
```

## Components

| Module | Role |
|---|---|
| `crates/world/src/network_view.rs` | `MAX_COMPACT_SEATS = 254`, `MAX_TOTAL_AXES = 2048`, lossless parent-before-child `export_subtree` / `import_subtree` / `remove_subtree`, read-only kinematic border-ghost physics mirroring (`sync_border_ghosts`), and script `CrossShardIntent` inbox/outbox bridges (`push_mesh_inbox_intent`, `drain_mesh_outbox_intents`). |
| `crates/engine/src/network/relevancy.rs`, `room.rs`, `host.rs` | Multi-threaded `project_seats_parallel` wired into `Room::sync_projected_batch` and live `host.rs` projected tick pushes (bit-for-bit parity verified across 32 and 200 seats). |
| `crates/engine/src/network/mesh/protocol.rs` | Shared wire contract: `ShardId`, `GlobalNetId`, `CellBounds`, `MeshTopology`, `MeshEntity`, `EntitySubtreeSnapshot`, `BorderGhost`/`GhostBatch`, `HandoffOffer`/`HandoffAck`/`HandoffReject`, `CrossShardIntent`, `SlabFrame`, `SeatRoute`, `ShardHealth`, `RebalancePlan`, `CheckpointBatch`, `RecoverEntities`, `ProxySubscribe`, `RequestSpawn`/`SpawnAck`, and `"PM"` binary framing. |
| `crates/engine/src/network/mesh/shard.rs` & `shard_server.rs` | `MeshShard` + live `ShardServer`: `world::Run` + `TickSlab` simulation loop, 1-cell border halo ghosts mirrored into physics, `2.5 m` hysteresis handoffs with in-flight input buffering and rollback, active `RebalancePlan::Split` drains, `RecoverEntities` failover hydration, and periodic SQLite checkpoints. |
| `crates/engine/src/network/mesh/proxy.rs` & `proxy_server.rs` | `MeshProxy` + live `ProxyServer`: RFC 6455 WebSocket + HTTP `/health` & `/status`, stable `GlobalNetId <-> u32` client wire IDs, `(authority_epoch DESC, authoritative DESC, owner_shard ASC)` conflict resolution, visibility redaction, starvation-fair byte budgets, `0xB1` output, and transparent seat input routing. |
| `crates/engine/src/network/mesh/coordinator.rs` & `coordinator_server.rs` | `MeshCoordinator`, SQLite `MeshStore`, and live `CoordinatorServer`: disjoint topology enforcement, heatmap-balanced hot-cell splits & cold-cell merges, checkpoint storage, and automated heartbeat-timeout shard crash failover onto idle standbys or healthy neighbors. |
| `crates/engine/src/network/mesh/transport.rs`, `tls.rs` & `cli.rs` | Framed TCP & mutual TLS (`rustls`) `MeshListener` / `MeshConnection` / `MeshStream` with constant-time auth and bounded 4 MiB frames, plus `pe mesh` / `pe proxy` / `pe mesh soak` CLI entrypoints. |
| `crates/engine/src/network/mesh/soak.rs` & `tests/mesh_soak.rs` | Multi-process 200+ seat soak benchmark harness spawning real `pe mesh` OS processes under sustained client load, live hot-splits, and shard process kills, reporting p50/p95 frame intervals and proxy Mbps bandwidth. |

## Verification

```sh
cargo test --locked -p world --lib network_view
cargo test --locked -p engine --lib network::mesh
cargo test --locked -p engine --lib network::relevancy
cargo test --locked -p engine --lib network::room
cargo test --locked -p engine --test mesh_soak -- --nocapture
```
