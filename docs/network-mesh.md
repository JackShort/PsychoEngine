# Layer 2 Multi-Server World Meshing

PsychoEngine's networking is stacked in two compatible layers:

1. **Layer 1 — Iris-style Server-Projected Replication ([network.md](network.md), [network-rooms.md](network-rooms.md)):**
   Single-shard rooms now scale up to **254 seats** (`0..=253`, below `PLAYER_NONE = 255`), **2,048 active axes/tick**, **320 WebSocket peers / 512 connections**, quantize-once `TickSlab`, multi-threaded `relevancy::project_seats_parallel` (`std::thread::scope`, bit-for-bit identical to sequential projection), `0xB1` binary deltas, and WebTransport UDP datagrams. Single-player exports and v1 lockstep recordings remain 100% standalone and unchanged.
2. **Layer 2 — Multi-Server World Meshing (`crates/engine/src/network/mesh/`):**
   Splits one continuous 3D cell-streamed world (`cells.stream`) across multiple cooperating shard authorities behind an Edge Replication Proxy, so browser clients keep one persistent connection with zero loading screens or entity pops across server boundaries.

```text
  Browser Clients (1 WS + WebTransport connection each — zero reconnects)
         │                                       │
         ▼                                       ▼
  ┌──────────────────────────────────────────────────────┐
  │  MeshProxy (`mesh/proxy.rs`)                         │
  │  • Bijective GlobalNetId <-> u32 wire ID table       │
  │  • Epoch-fenced multi-shard SlabFrame merge          │
  │  • Unified visibility, hierarchy, budget & 0xB1 out  │
  │  • Transparent seat input routing across migrations  │
  └───────────────┬──────────────────────┬───────────────┘
                  │ SlabFrames & Inputs  │
         ┌────────▼────────┐    ┌────────▼────────┐
         │ Shard A         │◄──►│ Shard B         │  ◄── Framed TCP S2S (`mesh/transport.rs`)
         │ `mesh/shard.rs` │    │ `mesh/shard.rs` │      1-cell border ghosts, atomic handoff,
         └────────┬────────┘    └────────┬────────┘      deduplicated CrossShardIntents
                  └──────────┬───────────┘
                             ▼
            MeshCoordinator + SQLite MeshStore (`mesh/coordinator.rs`)
```

## Components

| Module | Role |
|---|---|
| `crates/world/src/network_view.rs` | `MAX_COMPACT_SEATS = 254`, `MAX_TOTAL_AXES = 2048`, plus lossless parent-before-child `export_subtree`, `import_subtree`, and `remove_subtree` / `remove_exported_subtree` for live `world::State` handoff. |
| `crates/engine/src/network/relevancy.rs` | Deterministic multi-threaded `project_seats_parallel` across immutable `&TickSlab` + `&SpatialGrid` (bit-for-bit parity verified across 200 seats). |
| `crates/engine/src/network/mesh/protocol.rs` | Shared wire contract: `ShardId`, `GlobalNetId` (64-bit packed `(origin_shard, local_id)`), `CellBounds`, `MeshTopology`, `MeshEntity`, `EntitySubtreeSnapshot`, `BorderGhost`/`GhostBatch`, `HandoffOffer`/`HandoffAck`/`HandoffReject`, `CrossShardIntent`, `SlabFrame`, `SeatRoute`, `ShardHealth`, `RebalancePlan`, and length-prefixed `"PM"` binary framing. |
| `crates/engine/src/network/mesh/shard.rs` | `MeshShard`: 1-cell border halo ghost mirroring & expiry, hysteresis crossing detection (`2.5 m` default, preventing seam oscillation), atomic 2-step subtree handoff (`Owned -> Migrating -> Ghost` / `Owned` at `epoch + 1`) with pre- & post-offer input buffering, clean abort rollback, and deduplicated deterministic `CrossShardIntent` inbox. |
| `crates/engine/src/network/mesh/proxy.rs` | `MeshProxy`: stable `GlobalNetId <-> u32` client wire ID registry (zero despawn/respawn flicker across handoffs), `(authority_epoch DESC, authoritative DESC, owner_shard ASC)` conflict resolution, cross-shard declarative visibility redaction, parent-before-child ordering, byte-budget + starvation pacing, `0xB1` `codec::encode_delta` output, and transparent seat input routing. |
| `crates/engine/src/network/mesh/coordinator.rs` | `MeshCoordinator` (disjoint topology enforcement, heatmap-balanced hot-cell splits & cold-cell merges with cooldown) and SQLite `MeshStore` (versioned topology, epoch-fenced entity checkpoints, crash recovery, and rebalance audit log). |
| `crates/engine/src/network/mesh/transport.rs` | Framed TCP `MeshListener` / `MeshConnection` with constant-time shared-token `Hello`/`Welcome` handshake, bounded 4 MiB frames, and arbitrary chunk reassembly. |

## Verification

```sh
cargo test --locked -p world --lib network_view
cargo test --locked -p engine --lib network::mesh
cargo test --locked -p engine --lib network::relevancy
cargo test --locked -p engine --lib network::room
```
